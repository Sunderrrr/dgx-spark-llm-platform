"use client";

import { useEffect, useState, type CSSProperties } from "react";
import { VStack } from "@astryxdesign/core/Stack";
import { Center } from "@astryxdesign/core/Center";
import { Card } from "@astryxdesign/core/Card";
import { Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { Button } from "@astryxdesign/core/Button";
import { Icon } from "@astryxdesign/core/Icon";
import { Banner } from "@astryxdesign/core/Banner";
import { Divider } from "@astryxdesign/core/Divider";
import { ShieldCheckIcon, ArrowRightOnRectangleIcon, CpuChipIcon } from "@heroicons/react/24/outline";
import { getPasskeyAssertion } from "@/lib/webauthn";
import { useT, tServer } from "@/lib/i18n";
import { useBranding } from "@/lib/branding";
import { useCsrf } from "@/lib/useCsrf";
import { OwnerSetup } from "./OwnerSetup";

// Self-hosted (public/login-bg*.jpg) to respect the CSP img-src 'self' —
// no dependency on an external CDN. Photos: snowy forests, Nordic landscapes (Unsplash).
const BACKGROUNDS = ["/login-bg.jpg", "/login-bg-2.jpg", "/login-bg-3.jpg"];

// The `next` target carried by the login URL. The server validated it and put
// it in the redirect's Location; with `redirect: "manual"` the page cannot read
// that header, so it re-applies the same rule: a local relative path only, never
// a scheme, a protocol-relative `//host`, a backslash or a control character.
function safeNext(): string {
  const raw = new URLSearchParams(window.location.search).get("next") ?? "";
  if (!raw.startsWith("/") || raw.startsWith("//") || raw.includes("://") || raw.includes("\\") || /[\u0000-\u001F\u007F-\u009F]/.test(raw)) return "/";
  return raw;
}

export default function LoginPage() {
  const t = useT();
  const brand = useBranding();
  // One CSRF token per page load, from the root provider. The page used to
  // fetch its own too: two concurrent /api/csrf calls could create two
  // anonymous sessions, leaving the page holding one token while the browser
  // sent the other session's cookie — the first POST then failed with 400.
  const csrf = useCsrf();
  const [oidcEnabled, setOidcEnabled] = useState(false);
  // A fresh instance: nobody administers it, the page creates the owner.
  const [setupRequired, setSetupRequired] = useState(false);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState("");
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [bg, setBg] = useState(BACKGROUNDS[0]);

  useEffect(() => {
    // Refusal returned by the SSO callback: the URL flag is read client-side,
    // not via useSearchParams (which would require a Suspense boundary at
    // pre-render, for a fully static page).
    const refused = new URLSearchParams(window.location.search).get("refused");
    if (refused === "blocked") {
      // eslint-disable-next-line react-hooks/set-state-in-effect
      setError(t("Accès révoqué pour ce compte. Contacte un administrateur."));
    } else if (refused === "passkey") {
      // The SSO door refuses a session while a passkey is enabled: the second
      // factor is only checked by the password form.
      setError(t("Ce compte exige sa clé de sécurité : connecte-toi avec le mot de passe, puis valide la clé."));
    } else if (refused === "managed") {
      // The SSO callback refused a name the portal manages: say which door to use.
      setError(t("Ce nom est géré par la plateforme : connecte-toi avec son mot de passe, pas par le SSO."));
    }
  }, [t]);

  useEffect(() => {
    // Chosen client-side after mount (not in the SSR render) to avoid
    // a hydration mismatch — a random draw would differ between server and client.
    // eslint-disable-next-line react-hooks/set-state-in-effect
    setBg(BACKGROUNDS[Math.floor(Math.random() * BACKGROUNDS.length)]);
    fetch("/api/config")
      .then((r) => (r.ok ? r.json() : { oidc_enabled: false }))
      .then((d) => {
        setOidcEnabled(d.oidc_enabled);
        setSetupRequired(!!d.setup_required);
      })
      .catch(() => {});
  }, []);

  const pageStyle: CSSProperties = {
    minHeight: "100vh",
    backgroundImage: `linear-gradient(rgba(10,15,20,.45), rgba(10,15,20,.25)), url(${bg})`,
    backgroundSize: "cover",
    backgroundPosition: "center",
  };

  async function submit() {
    if (!username || !password || !csrf) return;
    setIsSubmitting(true);
    setError("");
    try {
      // `redirect: "manual"` keeps the 302 out of fetch. Following it used to
      // render the whole home page for nothing, then call /api/whoami, then
      // trigger a second full page load. On success the answer is an opaque
      // redirect (status 0) and the browser has already stored the session
      // cookie that the navigation below needs.
      // The target comes from this page's own `next` parameter and is
      // re-validated by `safeNext()`; it is also sent to the server so the
      // 302's Location carries the same server-validated path.
      const target = safeNext();
      const post = (token: string) =>
        fetch(target === "/" ? "/login" : `/login?next=${encodeURIComponent(target)}`, {
          method: "POST",
          credentials: "include",
          redirect: "manual",
          headers: { "Content-Type": "application/x-www-form-urlencoded", "X-CSRFToken": token },
          body: new URLSearchParams({ username, password }).toString(),
        });
      const res = await post(csrf);
      // A 400 here is a CSRF refusal, not a wrong password: the session may
      // have expired or its cookie been replaced. Say so instead of retrying
      // silently behind the user's back.
      if (res.type === "opaqueredirect" || res.status === 0) {
        // Deliberate full reload: the new session cookie must reach the server
        // render. `safeNext()` is the target the server validated.
        window.location.assign(target);
        return;
      }
      // 2nd factor: valid password/LDAP but the passkey is required. The backend
      // returns a {webauthn_required, publicKey, nonce} JSON and does NOT set the
      // session yet. We trigger `navigator.credentials.get` then finalize via
      // /api/security/verify-login (which, for its part, opens the session).
      const ct = res.headers.get("content-type") ?? "";
      if (res.ok && ct.includes("application/json")) {
        const body = await res.json().catch(() => null);
        if (body?.webauthn_required) {
          await complete2FA(body, csrf);
          return;
        }
      }
      if (res.status === 400) {
        setError(t("Session expirée — recharge la page et réessaie."));
      } else if (res.status === 403) {
        // Account blocked by an administrator: the server sends the exact message.
        // Without this branch, the person read « identifiants incorrects » and
        // retried a password that was fine.
        const body = await res.json().catch(() => null);
        setError(body?.error ? tServer(body.error, t) : t("Accès révoqué pour ce compte. Contacte un administrateur."));
      } else if (res.ok) {
        // A 200 where a 302 was expected (some proxy rewrote it): the session
        // is open, continue to the target.
        window.location.assign(target);
      } else {
        setError(t("Identifiants incorrects."));
      }
    } catch (e) {
      const msg = (e as Error)?.message;
      setError(
        msg === "create-cancelled"
          ? t("Double authentification annulée.")
          : msg
            ? tServer(msg, t)
            : t("Erreur réseau — réessaie."),
      );
    } finally {
      setIsSubmitting(false);
    }
  }

  async function complete2FA(body: { publicKey: Record<string, unknown>; nonce: string }, token: string) {
    const assertion = await getPasskeyAssertion(body.publicKey);
    const res = await fetch("/api/security/verify-login", {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json", "X-CSRFToken": token },
      body: JSON.stringify({ nonce: body.nonce, credential: assertion }),
    });
    if (!res.ok) {
      const j = await res.json().catch(() => ({}));
      setError(j?.error ? tServer(j.error, t) : t("Vérification de la clé échouée."));
      return;
    }
    // Same full reload as the password login: a session was just opened.
    window.location.assign(safeNext());
  }

  return (
    <Center axis="both" height="100vh" style={pageStyle}>
      <Card padding={8} width="100%" maxWidth={400}>
        <VStack gap={5} hAlign="stretch">
          <VStack gap={1} hAlign="center">
            <Icon icon={CpuChipIcon} size="lg" color="accent" />
            <Text type="display-1" as="h1">
              {brand.name}
            </Text>
            <Text type="body" color="secondary" size="sm">{t("Plateforme IA privée · NVIDIA DGX Spark")}</Text>
          </VStack>

          {setupRequired ? <OwnerSetup csrf={csrf} /> : (<>
          {error && <Banner status="error" title={error} />}

          <VStack gap={3}>
            <TextInput label={t("Identifiant")} value={username} onChange={setUsername} size="lg" hasAutoFocus />
            <TextInput
              label={t("Mot de passe")}
              type="password"
              value={password}
              onChange={setPassword}
              size="lg"
              onKeyDown={(e: React.KeyboardEvent) => {
                if (e.key === "Enter") submit();
              }}
            />
            <Button
              label={t("Se connecter")}
              variant="primary"
              size="lg"
              icon={<Icon icon={ArrowRightOnRectangleIcon} size="sm" />}
              isDisabled={!username || !password || !csrf || isSubmitting}
              isLoading={isSubmitting}
              onClick={submit}
            />
          </VStack>

          {oidcEnabled && (
            <>
              <Divider label={t("Ou")} />
              <Button
                label={t("Se connecter avec le SSO {name}").replace("{name}", brand.name)}
                variant="secondary"
                size="lg"
                icon={<Icon icon={ShieldCheckIcon} size="sm" />}
                // /login/sso is a Flask route that redirects to Authentik:
                // a next/link navigation couldn't get out of it.
                // eslint-disable-next-line @next/next/no-location-assign-relative-destination
                onClick={() => (window.location.href = "/login/sso")}
              />
            </>
          )}
          </>)}
        </VStack>
      </Card>
    </Center>
  );
}
