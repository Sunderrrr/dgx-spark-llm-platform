"use client";

import { useEffect, useRef, useState } from "react";
import { getJSON } from "@/lib/api";
import type { Skill } from "@/lib/skills";

type SkillSummary = { id: number; name: string; description: string; enabled: boolean };

/**
 * The account's skill packages (SKILL.md), offered in the playground's « / »
 * menu. Loaded the first time that menu opens instead of on every page load:
 * a large package import weighs ~78 KB in JSON, and most arrivals never type
 * « / » (the server answers the list in a single query, see userdata::skills).
 */
export function useSkillPackages(active: boolean): Skill[] {
  const [pkgSkills, setPkgSkills] = useState<Skill[]>([]);
  const loaded = useRef(false);
  const loading = useRef(false);
  useEffect(() => {
    if (!active || loaded.current || loading.current) return;
    loading.current = true;
    let cancelled = false;
    getJSON<{ skills: SkillSummary[] }>("/api/skills")
      .then((r) => {
        if (cancelled) return;
        loaded.current = true;
        setPkgSkills(
          r.skills
            .filter((s) => s.enabled)
            .map((s) => ({
              id: `pkg:${s.id}`,
              name: s.name,
              alias: s.name,
              description: s.description,
              prompt: "",
              pkg: true,
            })),
        );
      })
      .catch(() => { /* no skill packages: the menu keeps the presets */ })
      .finally(() => { loading.current = false; });
    return () => { cancelled = true; };
  }, [active]);
  return pkgSkills;
}
