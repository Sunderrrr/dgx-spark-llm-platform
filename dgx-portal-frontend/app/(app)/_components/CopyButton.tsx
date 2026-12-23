"use client";

// Copy → check, shared by every « Copier » button of the application.
//
// Copying used to give a different answer on every screen: a toast here, a
// banner there, nothing most of the time — and never the icon flip the user
// looks for. This component owns the whole gesture: it writes through
// `lib/clipboard.ts` (the fallback that survives plain-HTTP LAN), flips the
// icon to a check for COPY_FEEDBACK_MS without changing the button's size,
// and announces the success once through a polite live region.
//
// WCAG 2.5.3 (Label in Name): when the button carries visible text, that text
// stays its accessible name for the whole confirmation — only the icon flips,
// and the live region carries the « Copié » announcement. Icon-only buttons
// (and the text-only variant, where the check replaces the word) have no
// visible label to contradict, so their accessible name becomes « Copié ».
//
// Failure keeps each screen's existing wording: the standard error toast by
// default, or `onFailure` where the page already reports errors differently
// (Support shows it in a banner). Success no longer also shows a toast — that
// would announce the copy twice to a screen reader.
//
// Appearance at rest is unchanged: same variant, size, icon choice and visible
// label as the Button it replaces. `showIcon={false}` covers the one text-only
// button (Admin → Config): the check takes the label's place in the same slot
// instead of adding an icon where there was none.

import { useEffect, useReducer, useRef, type MouseEvent, type ReactNode } from "react";
import { Button, type ButtonProps } from "@astryxdesign/core/Button";
import { Icon, type IconType } from "@astryxdesign/core/Icon";
import { Text } from "@astryxdesign/core/Text";
import { VisuallyHidden } from "@astryxdesign/core/VisuallyHidden";
import { useToast } from "@astryxdesign/core/Toast";
import { CheckIcon, ClipboardDocumentIcon } from "@heroicons/react/24/outline";
import { copyText } from "@/lib/clipboard";
import {
  COPY_FEEDBACK_MS,
  INITIAL_COPY_FEEDBACK,
  copyButtonAccessibleName,
  isCopyFeedbackActive,
  reduceCopyFeedback,
} from "@/lib/copy-feedback";
import { useT } from "@/lib/i18n";

export type CopyButtonProps = {
  /** Value written to the clipboard. */
  text: string;
  /** Visible label at rest, and the accessible name whenever it stays on
   *  screen; defaults to « Copier ». */
  label?: string;
  /** Label announced by the live region while the check shows (also the
   *  accessible name of controls with no visible word); defaults to « Copié ». */
  copiedLabel?: string;
  /** Resting icon; defaults to the clipboard-document outline. */
  icon?: IconType;
  variant?: ButtonProps["variant"];
  size?: ButtonProps["size"];
  isIconOnly?: boolean;
  isDisabled?: boolean;
  /** false keeps a text-only button: the check replaces the label in place. */
  showIcon?: boolean;
  /** Extra click handling (e.g. stop propagation inside a clickable row). */
  onClick?: ButtonProps["onClick"];
  /** Failure reporter; when omitted, the standard error toast is shown. */
  onFailure?: () => void;
};

export function CopyButton({
  text,
  label,
  copiedLabel,
  icon = ClipboardDocumentIcon,
  variant,
  size,
  isIconOnly = false,
  isDisabled = false,
  showIcon = true,
  onClick,
  onFailure,
}: CopyButtonProps) {
  const t = useT();
  const showToast = useToast();
  const [feedback, dispatch] = useReducer(reduceCopyFeedback, INITIAL_COPY_FEEDBACK);
  const requestRef = useRef(0);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, []);

  const copied = isCopyFeedbackActive(feedback);
  const restLabel = label ?? t("Copier");
  const doneLabel = copiedLabel ?? t("Copié");
  // A showIcon button keeps its word visible while the check shows (only the
  // icon flips), so its accessible name must stay that same word. Icon-only
  // and text-only buttons show no conflicting word and take « Copié ».
  const accessibleName = copyButtonAccessibleName({
    keepsVisibleLabel: !isIconOnly && showIcon,
    copied,
    restLabel,
    doneLabel,
  });

  function handleCopy(event: MouseEvent<HTMLButtonElement>) {
    onClick?.(event);
    const requestId = ++requestRef.current;
    dispatch({ type: "start", requestId });
    // A re-copy while the check is up restarts the window; the previous
    // timer must not clear the new confirmation early.
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    void copyText(text).then((ok) => {
      if (!mountedRef.current) return;
      if (!ok) {
        dispatch({ type: "failed", requestId });
        if (onFailure) onFailure();
        else showToast({ body: t("Copie impossible depuis ce navigateur."), type: "error" });
        return;
      }
      dispatch({ type: "succeeded", requestId });
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        if (mountedRef.current) dispatch({ type: "expired", requestId });
      }, COPY_FEEDBACK_MS);
    });
  }

  // Two stacked layers in the same grid cell: swapping their opacity/scale
  // cannot move the icon box or the button's width.
  const iconSwap = (
    <Text as="span" type="inherit" className={`uif-copy-icon${copied ? " is-copied" : ""}`} aria-hidden="true">
      <Text as="span" type="inherit" className="uif-copy-icon-layer uif-copy-icon-rest">
        <Icon icon={icon} size="sm" />
      </Text>
      <Text as="span" type="inherit" className="uif-copy-icon-layer uif-copy-icon-check">
        <Icon icon={CheckIcon} size="sm" />
      </Text>
    </Text>
  );

  // Text-only variant: the invisible rest label sizes the slot so the check
  // fits where « Copier » was, without nudging the neighbours.
  const textSwap = (
    <Text as="span" type="inherit" className={`uif-copy-text${copied ? " is-copied" : ""}`} aria-hidden="true">
      <Text as="span" type="inherit" className="uif-copy-text-layer uif-copy-text-rest">{restLabel}</Text>
      <Text as="span" type="inherit" className="uif-copy-text-layer uif-copy-text-check">
        <Icon icon={CheckIcon} size="sm" />
      </Text>
    </Text>
  );

  const common = {
    label: accessibleName,
    variant,
    size,
    isDisabled,
    onClick: handleCopy,
  };
  let button: ReactNode;
  if (isIconOnly) {
    button = <Button {...common} isIconOnly icon={iconSwap} />;
  } else if (showIcon) {
    // The visible word stays « Copier »; `label` is that same word, so Astryx
    // keeps it as the accessible name (WCAG 2.5.3) instead of swapping it
    // to « Copié » while the text still reads « Copier ».
    button = (
      <Button {...common} icon={iconSwap}>
        {restLabel}
      </Button>
    );
  } else {
    button = <Button {...common}>{textSwap}</Button>;
  }

  return (
    <>
      {button}
      {/* A swapped aria-label is not reliably announced; the toast that used
          to confirm a copy is gone, so this polite status is the single
          success announcement. For buttons with visible text it is also the
          only thing that changes on success: the accessible name keeps the
          visible word. Failures are still reported by the toast or the
          caller's banner — nothing is written here then. */}
      <VisuallyHidden role="status" aria-live="polite" aria-atomic="true">
        {copied ? doneLabel : ""}
      </VisuallyHidden>
    </>
  );
}
