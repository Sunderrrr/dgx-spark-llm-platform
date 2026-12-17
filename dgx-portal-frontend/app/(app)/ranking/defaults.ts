// The ranking's default view, read by the server page and the client alike
// (a constant exported from a "use client" module is only a reference on the
// server side, so it lives here).
//
// It opens on the week, not the day: at local midnight the day period has no
// rows until the first request, so the comparison trends disappear and the
// page reads « No consumption over this period » (reported 2026-12-17). The
// day stays one click away and explains that empty morning itself.
export const RANKING_DEFAULT = { period: "week", metric: "total" } as const;
