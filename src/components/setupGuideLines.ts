import { t } from "../i18n";

/**
 * What Aster says on each screen of setup: short, first person, one idea. Only shown in the
 * bubble beside the mascot; elsewhere setup speaks plainly.
 */
const LINES: Record<string, string[]> = {
  "appearance-theme": ["Light or dark? Which do you prefer?"],
  artwork: ["With SteamGridDB I find covers, backgrounds and logos for your games."],
  iidb: ["With an iiDB key I can fetch details and artwork for even more games."],
  games: ["Here are the games I found. Connect your stores and I'll bring in the rest."],
  folders: ["Got other games on your PC? Show me the folder and I'll check it right away!"],
  "emulation-intro": ["Let's import your ROMs into Aster!"],
  // The search says what it is doing as it goes: one line per phase, on the same bubble.
  "emulation-search": ["Let's have a look at your collection…"],
  "emulation-search:metadata": ["I'm putting the library in order…"],
  "emulation-search:artwork": ["Now let's download the covers and other artwork as a finishing touch."],
  "emulation-search:emulator": ["I'm downloading an emulator: your games need it to run."],
  "emulation-search:emulators": ["I'm downloading the emulators: your games need them to run."],
  // The emulator setup after the review: some emulators may already be on the PC, so it doesn't say «downloading».
  "emulation-search:setup": ["I'm getting the emulators ready for your games."],
  "emulation-search:bios": ["I’ll download the system files I can and set up the BIOS files you already have."],
  "emulation-search:error": ["Something stopped me. I wrote what happened right below."],
  "emulation-empty": ["I didn’t find any console games. Show me a folder."],
  "emulation-consoles": ["I found these consoles. Choose the ones you want to include."],
  "emulation-graphics": ["I can change how your console games look."],
  music: ["How about some music while you play or let loose?"],
  streaming: ["Films and series too: link Stremio and I'll keep them here."],
  discord: ["Connect Discord and I'll show you who's online."],
  weather: ["Tell me your city and I'll tell you what the weather's like."],
  news: ["Knowledge is power! Which news outlets are your favourites?"],
  start: ["How do you want your PC to start?"],
  "start-options": ["You can change how I run in Gaming Mode from Settings."],
  done: ["That's it, everything is ready.", "Have fun!"],
};

export function guideLines(key: string): string[] {
  return (LINES[key] ?? []).map((line) => t(line));
}

/** Localize each accent as two lines with a pause in the middle. */
const ACCENT_LINES: Record<string, string> = {
  Automatic: "What if I pick the colour based on what I see?\nWhat do you think?",
  Yellow: "Yellow.\nThat’s the last time I take a taxi in San Francisco, I swear!",
  Blue: "Blue, ah?\nGotta go fast!",
  Green: "Green, like the fields of Hyrule…\nSo relaxing!",
  Orange: "Orange.\nLike the fruit that strange marsupial brought me…",
  Red: "Red…\nCome to think of it, that plumber did a really good job!",
  Purple: "Purple. That little dragon who keeps bumping into things…\nWhere did he get to?",
  Pink: "Pink. That little ball was so cute…\nBut it ate everything!",
};

export function accentLines(label: string): string[] {
  return t(ACCENT_LINES[label] ?? ACCENT_LINES.Yellow).split("\n");
}
