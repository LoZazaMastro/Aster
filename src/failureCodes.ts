/**
 * Native commands still answer with the sentence the player reads; their signatures stay as they are.
 * The sentences a screen acts on are named here once, each under the code src-tauri/src/failure.rs uses
 * for the same reason (or a code of the same shape where the backend has none yet). Screens decide on
 * the code, so a reworded message is changed in one place only.
 */
const FIXED = {
  "epic.link_required": ["Link your Epic account to view achievements"],
  "xbox.signed_out": ["Not signed in to Xbox", "Your Xbox session expired. Reconnect your account."],
  "steam.signed_out": ["Not signed in to Steam", "Steam session expired: sign in again"],
  "playnite.selection_cancelled": ["Selection cancelled"],
  "youtube.unavailable": ["YouTube audio is unavailable for this video."],
  "youtube.verification": ["YouTube requires verification before providing this audio."],
  "youtube.rate_limited": ["YouTube is limiting requests. Try again in a minute."],
  "theme.download_failed": ["Could not download the audio"],
  "theme.download_cancelled": ["Download cancelled."],
  "iidb.key_required": ["iiDB API key required"],
  "iidb.key_invalid": ["iiDB API key invalid"],
  "iidb.rate_limited": ["iiDB request limit reached"],
  "process.protected": ["This process is protected"],
  "process.gone": ["This process has already ended"],
  // Spotify's commands answer with short words of their own, found inside a longer reply.
  "spotify.not_connected": ["not-connected"],
  "spotify.signed_out": ["signed-out"],
} as const satisfies Record<string, readonly string[]>;

export type FailureCode = keyof typeof FIXED;

const textOf = (error: unknown) => typeof error === "string" ? error : error instanceof Error ? error.message : String(error);

/**
 * The code of a failure whose whole message is one of the fixed ones. Pass the interface's `t` when the
 * message may already have been translated.
 */
export function failureCode(error: unknown, translate?: (text: string) => string): FailureCode | undefined {
  if (error === null || error === undefined) return undefined;
  const text = textOf(error);
  for (const [code, messages] of Object.entries(FIXED) as [FailureCode, readonly string[]][]) {
    if (messages.some((fixed) => text === fixed || (!!translate && text === translate(fixed)))) return code;
  }
  return undefined;
}

/** Whether a message, possibly wrapped in a longer one, carries the failure with this code. */
export function carriesFailure(error: unknown, code: FailureCode): boolean {
  const text = textOf(error);
  return FIXED[code].some((fixed) => text.includes(fixed));
}
