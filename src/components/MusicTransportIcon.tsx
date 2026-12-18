const transportMarks = {
  previous: "M5 5h2v14H5zM19 4v16L8 12z",
  play: "m8 4 13 8-13 8z",
  pause: "M7 5h3v14H7zM14 5h3v14h-3z",
  next: "M17 5h2v14h-2zM5 4l11 8-11 8z",
  options: "M4 6h16v2H4zm0 5h16v2H4zm0 5h16v2H4z",
  close: "m5.5 7 1.5-1.5 5 5 5-5L18.5 7l-5 5 5 5-1.5 1.5-5-5-5 5L5.5 17l5-5z",
};

const lineMarks = {
  shuffle: "M3 6h3c5 0 7 12 12 12h3m-3-3 3 3-3 3M3 18h3c2 0 3-2 5-5m2-3c2-3 3-4 5-4h3m-3-3 3 3-3 3",
  repeat: "m16 3 4 4-4 4M4 12V9a2 2 0 0 1 2-2h14M8 21l-4-4 4-4m12-1v3a2 2 0 0 1-2 2H4",
};

export function MusicTransportIcon({ name }: { name: keyof typeof transportMarks | keyof typeof lineMarks }) {
  if (name === "shuffle" || name === "repeat") return <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round"><path d={lineMarks[name]} /></svg>;
  return <svg aria-hidden="true" viewBox="0 0 24 24" fill="currentColor"><path d={transportMarks[name]} /></svg>;
}
