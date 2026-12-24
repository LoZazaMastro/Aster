import type { PadProfile } from "./padProfiles";

export const PAD_HANDOFF_MS = 40;

export type PadClaim = { key: string; profile: PadProfile };
export type PadOwnership = {
  owner: PadClaim | null;
  ownerAt: number;
  pending: PadClaim | null;
};

export function initialPadOwnership(owner: PadClaim | null = null): PadOwnership {
  return { owner, ownerAt: -Infinity, pending: null };
}

/** The one real pad left, whose prompts go on when the pad in use leaves (a game's virtual one, at its end). */
export function onlyRealPad<T extends { virtual?: boolean }>(pads: readonly T[]): T | undefined {
  return pads.length === 1 && !pads[0].virtual ? pads[0] : undefined;
}

export function claimPad(state: PadOwnership, candidate: PadClaim, now: number): PadOwnership {
  if (state.owner?.key === candidate.key) {
    return { owner: candidate, ownerAt: Math.max(state.ownerAt, now), pending: null };
  }
  if (!state.owner || now - state.ownerAt >= PAD_HANDOFF_MS) {
    return { owner: candidate, ownerAt: now, pending: null };
  }
  return { ...state, pending: candidate };
}

export function settlePadClaim(state: PadOwnership, now: number): PadOwnership {
  if (!state.pending || now - state.ownerAt < PAD_HANDOFF_MS) return state;
  return { owner: state.pending, ownerAt: now, pending: null };
}
