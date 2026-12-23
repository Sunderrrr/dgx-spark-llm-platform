"use client";

// A sidebar count badge (pending requests, unread notifications). The parent
// owns the baseline/pulse tracking (`useBadgePulse`); this is the thin shell
// that renders the value and restarts the CSS pop on a new pulse token.
// Remounting on the token lets a second rise restart the keyframe even when
// the first animation has not ended. The pop is transform/opacity only, so
// the icon and the row keep their place; reduced motion disables it in CSS.

import { Badge, type BadgeVariant } from "@astryxdesign/core/Badge";

export type SidebarBadgeProps = {
  value: number;
  /** Token from `useBadgePulse`; changes restart the pop. */
  pulse: number;
  variant?: BadgeVariant;
};

export function SidebarBadge({ value, pulse, variant = "info" }: SidebarBadgeProps) {
  if (value <= 0) return null;
  return (
    <Badge
      key={pulse}
      className={pulse > 0 ? "uif-badge-pulse" : undefined}
      label={String(value)}
      variant={variant}
    />
  );
}
