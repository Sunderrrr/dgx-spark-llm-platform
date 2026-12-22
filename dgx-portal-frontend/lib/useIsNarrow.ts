"use client";

import { useEffect, useState } from "react";

/** True below the shell's mobile-navigation breakpoint (`lg`, < 1024 px). Used
 *  to collapse side-by-side layouts (Settings rail, OCR two columns, the
 *  playground artifact panel…) into a stacked/overlay form so nothing gets
 *  squeezed off-screen on phones and tablets. SSR-safe: starts false (desktop)
 *  and corrects on mount. */
export function useIsNarrow(maxWidth = 1023): boolean {
  const [narrow, setNarrow] = useState(false);
  useEffect(() => {
    const mq = window.matchMedia(`(max-width: ${maxWidth}px)`);
    const update = () => setNarrow(mq.matches);
    update();
    mq.addEventListener("change", update);
    return () => mq.removeEventListener("change", update);
  }, [maxWidth]);
  return narrow;
}
