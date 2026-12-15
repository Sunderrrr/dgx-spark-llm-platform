"use client";

import { useCallback, useRef } from "react";
import type { VoiceBeamMotion } from "voice-glow";

/**
 * Recreates voice-glow's former `processing` beam on top of its 0.5.0 `motion`
 * prop.
 *
 * voice-glow 0.5.0 moved the processing state (the halo gathers into a beam
 * that sweeps the composer while a dictation is transcribed) to its Pro
 * package: `processing`, `processingDuration`, `processingLevel`,
 * `processingEase`, `processingTravel`, `processingCurve` and `cornerFollow`
 * are gone. The public `motion` getter exposes the same motion fields, so this
 * hook keeps the effect with the 0.2.1 defaults the app relied on.
 *
 * The getter is sampled once per animation frame by VoiceBeam; all state lives
 * in a ref, so it never re-renders the composer.
 */

const DURATION = 1.1;
const LEVEL = 0.55;
const TRAVEL = 1.55;
const CURVE = 2.1;
const EASE = 0.6;
const CORNER_FOLLOW = 0.45;

type BeamState = {
  /** 0 = voice glow, 1 = gathered into the travelling beam. */
  scanA: number;
  /** Seconds travelled, continuous across processing sessions. */
  scanT: number;
  /** Timestamp of the previous sample, in seconds. */
  last: number;
  /** Set while inactive so the next session starts from rest. */
  restart: boolean;
};

function approach(current: number, target: number, dt: number, attack: number, release: number) {
  const tau = target > current ? attack : release;
  return current + (target - current) * (1 - Math.exp(-dt / Math.max(1e-3, tau)));
}

export function useVoiceProcessing(active: boolean, processing: boolean) {
  const stateRef = useRef<BeamState>({ scanA: 0, scanT: 0, last: 0, restart: false });

  return useCallback((): VoiceBeamMotion => {
    const state = stateRef.current;
    if (!active) state.restart = true;
    if (active && state.restart) {
      state.restart = false;
      state.scanA = 0;
      state.scanT = 0;
      state.last = 0;
    }

    const now = performance.now() / 1000;
    const dt = state.last ? Math.min(0.05, now - state.last) : 1 / 60;
    state.last = now;
    if (processing && state.scanA < 1e-3 && state.scanT === 0) state.scanT = DURATION / 2;
    const ease = Math.max(0.05, EASE);
    state.scanA = approach(state.scanA, processing ? 1 : 0, dt, ease * 0.9, ease * 0.8);
    if (processing) state.scanT += dt;
    else if (state.scanA < 1e-3) state.scanT = 0;

    const gather = state.scanA * state.scanA * (3 - 2 * state.scanA);
    const cycles = state.scanT / Math.max(0.05, DURATION);
    const whole = Math.floor(cycles);
    const part = cycles - whole;
    const eased = part < 0.5
      ? 0.5 * Math.pow(2 * part, CURVE)
      : 1 - 0.5 * Math.pow(2 - 2 * part, CURVE);
    const reduced = typeof window !== "undefined"
      && typeof window.matchMedia === "function"
      && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const sweep = reduced ? 0 : whole % 2 === 0 ? 2 * eased - 1 : 1 - 2 * eased;

    return {
      gather,
      offset: gather * TRAVEL * sweep,
      stretch: 1 - sweep * sweep,
      heldLevel: LEVEL,
      cornerFollow: CORNER_FOLLOW,
    };
  }, [active, processing]);
}
