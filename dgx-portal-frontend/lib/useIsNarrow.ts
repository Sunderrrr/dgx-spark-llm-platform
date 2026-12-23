"use client";

import { useEffect, useState } from "react";

/** True below the shell's mobile-navigation breakpoint (`lg`, < 1024 px). Used
 *  to collapse side-by-side layouts (Settings rail, OCR two columns, the
 *  playground artifact panel…) into a stacked/overlay form so nothing gets
 *  squeezed off-screen on phones and tablets. SSR-safe: starts false (desktop)
 *  and corrects on mount. The query spells out the same 1024 px threshold as
 *  the shell's `lg` breakpoint and `globals.css` (`@media (width < 1024px)`);
 *  pixels, unlike rem, do not move with the browser's default font size. */
const NARROW_QUERY = "(width < 1024px)";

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
