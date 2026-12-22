"use client";

import { useEffect, useState } from "react";

/** True below the shell's mobile-navigation breakpoint (`lg`, < 1024 px). Used
 *  to collapse side-by-side layouts (Settings rail, OCR two columns, the
 *  playground artifact panel…) into a stacked/overlay form so nothing gets
 *  squeezed off-screen on phones and tablets. SSR-safe: starts false (desktop)
 *  and corrects on mount. The query is the exact one `globals.css` uses
 *  (`@media (width < 64rem)`), so JS and CSS evaluate the same media query
 *  even when the browser's default font size is not 16 px. */
const NARROW_QUERY = "(width < 64rem)";

export function useIsNarrow(): boolean {
  const [narrow, setNarrow] = useState(false);
  useEffect(() => {
    const mq = window.matchMedia(NARROW_QUERY);
    const update = () => setNarrow(mq.matches);
    update();
    mq.addEventListener("change", update);
    return () => mq.removeEventListener("change", update);
  }, []);
  return narrow;
}
