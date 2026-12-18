// Sample local music library for `npm run dev` in a browser (no Tauri, no folder preview).
// It reproduces what the native scanner sends: album ids, album artists, compilations and
// covers of very different sizes, so the Music Home, the Library and the album grouping can
// be checked without a real collection.
//
// localStorage "aster.mockMusic": "many" (default), "few" (three albums) or "none".
// localStorage "aster.mockMusicSlow": "1" serves covers from https://mock-covers.invalid/
// (answered, slowly, by the QA scripts) to check the loading shimmer and the fade-in.
import type { Track } from "./asterApi";

type AlbumSeed = {
  title: string;
  artist: string;
  year: number;
  /** Pixel side of the cover; 0 = no artwork at all. */
  cover: number;
  hue: number;
  tracks: (string | [title: string, artist: string])[];
  compilation?: boolean;
  /** Folder name, when two albums share a title. */
  folder?: string;
  genres?: string[];
};

const COMPILATION = "Various Artists";

const albums: AlbumSeed[] = [
  { title: "Get On Up - The James Brown Story (Original Motion Picture Soundtrack)", artist: COMPILATION, compilation: true, year: 2014, cover: 1400, hue: 28, genres: ["Soundtrack", "Funk"], tracks: [
    ["Out of Sight", "James Brown"], ["Please Please Please", "James Brown & The Famous Flames"], ["Tutti Frutti", "Little Richard"],
    ["Strange Things Happening Every Day", "Sister Rosetta Tharpe"], ["I Got the Feelin'", "James Brown"], ["Night Train", "The Famous Flames"],
    ["Cold Sweat", "James Brown"], ["Get Up Offa That Thing", "James Brown"], ["Ain't That a Groove", "The J.B.'s"],
  ] },
  { title: "Pulp Fiction (Music from the Motion Picture)", artist: COMPILATION, compilation: true, year: 1994, cover: 1000, hue: 4, genres: ["Soundtrack"], tracks: [
    ["Misirlou", "Dick Dale & His Del-Tones"], ["Jungle Boogie", "Kool & The Gang"], ["Let's Stay Together", "Al Green"],
    ["Son of a Preacher Man", "Dusty Springfield"], ["You Never Can Tell", "Chuck Berry"],
  ] },
  { title: "Greatest Hits", artist: "Queen", year: 1981, cover: 1200, hue: 350, folder: "Queen - Greatest Hits", tracks: ["Bohemian Rhapsody", "Another One Bites the Dust", "Killer Queen", "Fat Bottomed Girls", "Bicycle Race"] },
  { title: "Greatest Hits", artist: "ABBA", year: 1975, cover: 600, hue: 205, folder: "ABBA - Greatest Hits", tracks: ["SOS", "Mamma Mia", "Waterloo", "Hasta Mañana"] },
  { title: "Abbey Road", artist: "The Beatles", year: 1969, cover: 1600, hue: 120, tracks: ["Come Together", "Something", "Here Comes the Sun", "Octopus's Garden"] },
  { title: "Abbey Road (Remastered)", artist: "The Beatles", year: 2019, cover: 3000, hue: 140, tracks: ["Come Together (2019 Mix)", "Because (2019 Mix)"] },
  { title: "Discovery", artist: "Daft Punk", year: 2001, cover: 1500, hue: 290, tracks: ["One More Time", "Aerodynamic", "Digital Love", "Harder, Better, Faster, Stronger"] },
  { title: "Homework", artist: "Daft Punk", year: 1997, cover: 250, hue: 40, tracks: ["Revolution 909", "Da Funk", "Around the World"] },
  { title: "OK Computer", artist: "Radiohead", year: 1997, cover: 1200, hue: 190, tracks: ["Airbag", "Paranoid Android", "Karma Police", "No Surprises"] },
  { title: "Kid A", artist: "Radiohead", year: 2000, cover: 1000, hue: 10, tracks: ["Everything in Its Right Place", "Kid A", "Idioteque"] },
  { title: "In Rainbows", artist: "Radiohead", year: 2007, cover: 700, hue: 60, tracks: ["15 Step", "Nude", "Reckoner", "Videotape"] },
  { title: "Nevermind", artist: "Nirvana", year: 1991, cover: 1400, hue: 215, tracks: ["Smells Like Teen Spirit", "In Bloom", "Come as You Are", "Lithium"] },
  { title: "Ten", artist: "Pearl Jam", year: 1991, cover: 500, hue: 330, tracks: ["Once", "Even Flow", "Alive", "Jeremy"] },
  { title: "The Miseducation of Lauryn Hill", artist: "Lauryn Hill", year: 1998, cover: 1200, hue: 30, tracks: ["Lost Ones", "Ex-Factor", "Doo Wop (That Thing)"] },
  { title: "Mezzanine", artist: "Massive Attack", year: 1998, cover: 1600, hue: 0, tracks: ["Angel", "Risingson", "Teardrop", "Inertia Creeps"] },
  { title: "Dummy", artist: "Portishead", year: 1994, cover: 0, hue: 250, tracks: ["Mysterons", "Sour Times", "Glory Box", "Roads"] },
  { title: "Blue Lines", artist: "Massive Attack", year: 1991, cover: 900, hue: 220, tracks: ["Safe from Harm", "Unfinished Sympathy"] },
  { title: "Vespertine", artist: "Björk", year: 2001, cover: 1200, hue: 180, tracks: ["Hidden Place", "Cocoon", "Pagan Poetry"] },
  { title: "Homogenic", artist: "Björk", year: 1997, cover: 800, hue: 300, tracks: ["Hunter", "Jóga", "Bachelorette"] },
  { title: "Elephant", artist: "The White Stripes", year: 2003, cover: 1200, hue: 355, tracks: ["Seven Nation Army", "The Hardest Button to Button", "Ball and Biscuit"] },
  { title: "Is This It", artist: "The Strokes", year: 2001, cover: 1000, hue: 18, tracks: ["Is This It", "Someday", "Last Nite", "Hard to Explain"] },
  { title: "Funeral", artist: "Arcade Fire", year: 2004, cover: 1400, hue: 45, tracks: ["Neighborhood #1 (Tunnels)", "Wake Up", "Rebellion (Lies)"] },
  { title: "Back to Black", artist: "Amy Winehouse", year: 2006, cover: 1200, hue: 340, tracks: ["Rehab", "You Know I'm No Good", "Back to Black", "Tears Dry on Their Own"] },
  { title: "Random Access Memories", artist: "Daft Punk", year: 2013, cover: 2000, hue: 48, tracks: ["Give Life Back to Music", "Instant Crush", "Get Lucky (feat. Pharrell Williams)"] },
  { title: "Rumours", artist: "Fleetwood Mac", year: 1977, cover: 1400, hue: 25, tracks: ["Dreams", "Go Your Own Way", "The Chain", "Don't Stop"] },
  { title: "The Dark Side of the Moon", artist: "Pink Floyd", year: 1973, cover: 1600, hue: 265, tracks: ["Speak to Me", "Time", "Money", "Us and Them"] },
  { title: "Thriller", artist: "Michael Jackson", year: 1982, cover: 1200, hue: 15, tracks: ["Wanna Be Startin' Somethin'", "Thriller", "Beat It", "Billie Jean"] },
  { title: "Purple Rain", artist: "Prince & The Revolution", year: 1984, cover: 1000, hue: 275, tracks: ["Let's Go Crazy", "When Doves Cry", "Purple Rain"] },
  { title: "Live", artist: "Nirvana", year: 1996, cover: 700, hue: 200, folder: "Nirvana - Live", tracks: ["Aneurysm", "Drain You"] },
  { title: "Live", artist: "Pearl Jam", year: 1998, cover: 600, hue: 320, folder: "Pearl Jam - Live", tracks: ["Corduroy", "Given to Fly"] },
  { title: "Now That's What I Call Music! 50", artist: COMPILATION, compilation: true, year: 2001, cover: 900, hue: 100, tracks: [
    ["Can't Get You Out of My Head", "Kylie Minogue"], ["Clint Eastwood", "Gorillaz"], ["Teenage Dirtbag", "Wheatus"], ["Starlight", "The Supermen Lovers"],
  ] },
];

const few = new Set(["Abbey Road", "Discovery", "Get On Up: The James Brown Story"]);

/** A cover drawn at its real pixel size, with fine detail so upscaling shows. */
async function drawCover(seed: AlbumSeed, size: number) {
  const canvas = new OffscreenCanvas(size, size);
  const context = canvas.getContext("2d")!;
  const gradient = context.createLinearGradient(0, 0, size, size);
  gradient.addColorStop(0, `hsl(${seed.hue} 62% 46%)`);
  gradient.addColorStop(1, `hsl(${(seed.hue + 48) % 360} 58% 16%)`);
  context.fillStyle = gradient;
  context.fillRect(0, 0, size, size);
  // Hairlines one pixel apart: crisp at full resolution, mush when a thumbnail is stretched.
  context.strokeStyle = "rgba(255,255,255,.18)";
  context.lineWidth = Math.max(1, size / 1200);
  for (let x = 0; x < size; x += Math.max(3, size / 160)) {
    context.beginPath(); context.moveTo(x, size * .56); context.lineTo(x + size * .1, size); context.stroke();
  }
  context.fillStyle = "rgba(255,255,255,.92)";
  context.font = `800 ${size * .085}px system-ui, sans-serif`;
  const words = seed.title.split(" ");
  let line = "", y = size * .16;
  for (const word of words) {
    const next = line ? `${line} ${word}` : word;
    if (context.measureText(next).width > size * .84 && line) { context.fillText(line, size * .08, y); line = word; y += size * .1; }
    else line = next;
  }
  context.fillText(line, size * .08, y);
  context.font = `600 ${size * .045}px system-ui, sans-serif`;
  context.fillStyle = "rgba(255,255,255,.75)";
  context.fillText(`${seed.artist} · ${size}×${size}px`, size * .08, size * .92);
  return URL.createObjectURL(await canvas.convertToBlob({ type: "image/jpeg", quality: .9 }));
}

/** A wide artist background (fanart.jpg), different from the square portrait. */
async function drawBackground(name: string, hue: number) {
  const canvas = new OffscreenCanvas(1920, 1080);
  const context = canvas.getContext("2d")!;
  const gradient = context.createLinearGradient(0, 0, 1920, 1080);
  gradient.addColorStop(0, `hsl(${hue + 40} 50% 22%)`);
  gradient.addColorStop(1, `hsl(${hue} 60% 55%)`);
  context.fillStyle = gradient;
  context.fillRect(0, 0, 1920, 1080);
  context.fillStyle = "rgba(255,255,255,.8)";
  context.font = "800 120px system-ui, sans-serif";
  context.fillText(`BACKGROUND · ${name}`, 760, 980);
  const blob = await canvas.convertToBlob({ type: "image/jpeg", quality: .85 });
  return URL.createObjectURL(blob);
}

async function drawPortrait(name: string, hue: number) {
  const size = 900;
  const canvas = new OffscreenCanvas(size, size);
  const context = canvas.getContext("2d")!;
  const gradient = context.createRadialGradient(size * .5, size * .38, size * .05, size * .5, size * .5, size * .7);
  gradient.addColorStop(0, `hsl(${hue} 40% 70%)`);
  gradient.addColorStop(1, `hsl(${hue} 45% 18%)`);
  context.fillStyle = gradient;
  context.fillRect(0, 0, size, size);
  context.fillStyle = `hsl(${hue} 30% 10% / .8)`;
  context.beginPath(); context.arc(size * .5, size * .42, size * .17, 0, Math.PI * 2); context.fill();
  context.beginPath(); context.ellipse(size * .5, size * .95, size * .33, size * .3, 0, 0, Math.PI * 2); context.fill();
  context.fillStyle = "rgba(255,255,255,.85)";
  context.font = `700 ${size * .06}px system-ui, sans-serif`;
  context.fillText(name, size * .06, size * .1);
  return URL.createObjectURL(await canvas.convertToBlob({ type: "image/jpeg", quality: .88 }));
}

let library: Promise<Track[]> | undefined;

function build(scenario: string, slow: boolean) {
  const chosen = scenario === "none" ? [] : scenario === "few" ? albums.filter(({ title }) => few.has(title)) : albums;
  return Promise.all(chosen.map(async (seed, albumIndex) => {
    const safe = (name: string) => name.replace(/[\\/:*?"<>|]/g, "");
    const folder = `C:\\Music\\${safe(seed.compilation ? "Compilations" : seed.artist)}\\${safe(seed.folder ?? seed.title)}`;
    const cover = !seed.cover ? null : slow ? `https://mock-covers.invalid/${albumIndex}-${seed.cover}.jpg` : await drawCover(seed, seed.cover);
    const albumId = `mock-album-${albumIndex}`;
    return seed.tracks.map((entry, index): Track => {
      const [title, artist] = typeof entry === "string" ? [entry, seed.artist] : entry;
      // "A & B" stays one artist, as the scanner does; "feat." credits split.
      const artists = artist.split(/\s+(?:feat\.|ft\.)\s+/);
      return {
        title, artist, artists, path: `${folder}\\${String(index + 1).padStart(2, "0")} ${title.replace(/[\\/:*?"<>|]/g, "")}.flac`,
        album: seed.title, albumArtist: seed.artist, albumId, compilation: seed.compilation, year: seed.year,
        trackNumber: index + 1, discNumber: 1, durationSeconds: 150 + ((albumIndex * 37 + index * 53) % 190),
        cover, embeddedCover: !!cover, genres: seed.genres,
      };
    });
  })).then(async (groups) => {
    const tracks = groups.flat();
    // A few artists with a portrait beside the music.
    const portraits = new Map<string, string>();
    for (const [name, hue] of [["Radiohead", 200], ["Daft Punk", 290], ["Björk", 170], ["James Brown", 30], ["Massive Attack", 0]] as const) {
      if (tracks.some(({ artists }) => artists?.includes(name))) portraits.set(name, await drawPortrait(name, hue));
    }
    // One artist also has a wide background beside the music.
    const backgrounds = new Map<string, string>();
    if (portraits.has("Radiohead")) backgrounds.set("Radiohead", await drawBackground("Radiohead", 200));
    return tracks.map((track) => {
      const found = track.artists?.filter((name) => portraits.has(name)) ?? [];
      if (!found.length) return track;
      const artistPortraits = Object.fromEntries(found.map((name) => [name, portraits.get(name)!]));
      const artistBackgrounds = backgrounds.size ? Object.fromEntries(found.filter((name) => backgrounds.has(name)).map((name) => [name, backgrounds.get(name)!])) : undefined;
      return { ...track, artistPortraits, artistPortrait: artistPortraits[track.artists![0]] ?? null, ...(artistBackgrounds && Object.keys(artistBackgrounds).length ? { artistBackgrounds } : {}) };
    });
  });
}

export function mockMusicLibrary(_folder: string): Promise<Track[]> {
  const scenario = localStorage.getItem("aster.mockMusic") ?? "many";
  const slow = localStorage.getItem("aster.mockMusicSlow") === "1";
  library ??= build(scenario, slow);
  return library;
}
