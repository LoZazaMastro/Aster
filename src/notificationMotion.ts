// Timings and targets transcribed from PlayhubNotificationsWpf.ps1 (Playhub Notifications 1.1.0).
import type { NoticeTheme } from "./notifications";
/** `easing` after the frames is one curve over the whole cue (its frames are then joined in straight lines);
 *  a text value (a shape, a colour) is used as it is. */
export type Cue = [part: string, property: string, frames: [ms: number, value: number | string | null, easing?: string][], easing?: string];

/** A closed outline of 72 points for `clip-path`, so one shape can turn into another point by point. */
function outline(radius: (angle: number) => number) {
  const points: string[] = [];
  for (let index = 0; index < 72; index++) {
    const angle = index / 72 * Math.PI * 2, reach = radius(angle);
    points.push(`${(50 + 50 * reach * Math.cos(angle)).toFixed(2)}% ${(50 + 50 * reach * Math.sin(angle)).toFixed(2)}%`);
  }
  return `polygon(${points.join(",")})`;
}
/** Material's nine-lobed «cookie» and the rounded tile it settles into. */
const M3_COOKIE = outline((angle) => .9 + .1 * Math.cos(9 * angle));
export const M3_TILE = outline((angle) => .84 * (Math.abs(Math.cos(angle)) ** 4 + Math.abs(Math.sin(angle)) ** 4) ** -.25);
/** A real spring as a `linear()` curve: damping ratio and angular frequency over the cue's own length. */
function spring(damping: number, frequency: number) {
  const steps = 60, values: string[] = [], damped = frequency * Math.sqrt(1 - damping * damping);
  for (let index = 0; index <= steps; index++) {
    const time = index / steps;
    values.push((1 - Math.exp(-damping * frequency * time) * (Math.cos(damped * time) + damping * frequency / damped * Math.sin(damped * time))).toFixed(4));
  }
  values[steps] = "1";
  return `linear(${values.join(",")})`;
}
const M3_SPRING = spring(.42, 16);
const EASE = "ease-in-out";
/** Andrea, 15 Dec: the Xbox volume notice ends as a dot that shrinks while it fades. */
export const XBOX_COMPACT_EXIT: Cue[] = [
  ["surface","--ph-sx",[[720,1],[1030,0.12,"quint-in"]]],
  ["surface","--ph-sy",[[720,1],[1030,0.12,"quint-in"]]],
];
export const noticeMotion: Record<NoticeTheme, { enter: Cue[]; exit: Cue[] }> = {
  xbox: {
    enter: [
      ["surface","opacity",[[0,0],[100,1,"linear"]]],
      ["brand","opacity",[[25,0],[165,1,"quad-out"]]],
      ["brand","--ph-sx",[[0,0.78],[180,1.08,"back-out"],[280,1,"quad-out"]]],
      ["brand","--ph-sy",[[0,0.78],[180,1.08,"back-out"],[280,1,"quad-out"]]],
      ["surface","width",[[150,100],[670,600,"quint-out"]]],
      ["surface","--ph-x",[[150,0],[670,-250,"quint-out"]]],
      ["brand","opacity",[[500,null],[610,0,"cubic-in"]]],
      ["art","opacity",[[560,0],[710,1,"quad-out"]]],
      ["title","opacity",[[520,0],[700,1,"quad-out"]]],
      ["title","--ph-y",[[500,10],[740,0,"quint-out"]]],
      ["detail","opacity",[[700,0],[880,1,"quad-out"]]],
      ["detail","--ph-y",[[680,10],[920,0,"quint-out"]]],
    ],
    exit: [
      ["detail","opacity",[[0,null],[140,0,"cubic-in"]]],
      ["detail","--ph-y",[[0,null],[180,-10,"cubic-in"]]],
      ["title","opacity",[[70,null],[200,0,"cubic-in"]]],
      ["title","--ph-y",[[60,null],[240,-10,"cubic-in"]]],
      ["art","opacity",[[120,null],[230,0,"cubic-in"]]],
      ["brand","opacity",[[180,0],[300,1,"quad-out"]]],
      ["surface","width",[[210,null],[710,100,"quint-in"]]],
      ["surface","--ph-x",[[210,null],[710,0,"quint-in"]]],
      ["brand","--ph-sx",[[420,1],[600,1.08,"back-out"],[910,0.12,"quint-in"]]],
      ["brand","--ph-sy",[[420,1],[600,1.08,"back-out"],[910,0.12,"quint-in"]]],
      ["surface","opacity",[[900,null],[1030,0,"cubic-in"]]],
    ],
  },
  playstation: {
    enter: [
      ["surface","opacity",[[0,0],[190,1,"quad-out"]]],
      ["surface","--ph-x",[[0,18],[380,0,"quint-out"]]],
      ["art","opacity",[[90,0],[260,1,"quad-out"]]],
      ["art","--ph-sx",[[70,0.8],[330,1.06,"back-out"],[500,1,"quad-out"]]],
      ["art","--ph-sy",[[70,0.8],[330,1.06,"back-out"],[500,1,"quad-out"]]],
      ["copy","opacity",[[240,0],[460,1,"quad-out"]]],
      ["copy","--ph-x",[[220,12],[570,0,"quint-out"]]],
      ["badge","opacity",[[420,0],[590,1,"quad-out"]]],
      ["badge","--ph-sx",[[390,0.7],[610,1.08,"back-out"],[760,1,"quad-out"]]],
      ["badge","--ph-sy",[[390,0.7],[610,1.08,"back-out"],[760,1,"quad-out"]]],
      ["ring","opacity",[[0,0],[560,0.78,"quad-out"],[990,0,"quad-out"]]],
      ["ring","--ph-sx",[[540,0.92],[1000,1.9,"quint-out"]]],
      ["ring","--ph-sy",[[540,0.92],[1000,1.9,"quint-out"]]],
    ],
    exit: [
      ["copy","opacity",[[0,null],[140,0,"cubic-in"]]],
      ["badge","opacity",[[30,null],[170,0,"cubic-in"]]],
      ["art","--ph-sx",[[60,null],[270,0.9,"cubic-in"]]],
      ["art","--ph-sy",[[60,null],[270,0.9,"cubic-in"]]],
      ["surface","--ph-x",[[0,null],[300,14,"cubic-in"]]],
      ["surface","opacity",[[40,null],[320,0,"cubic-in"]]],
    ],
  },
  // «Costellazione» (Andrea's choice, 15 Dec): four stars light up, fall into the icon, the card appears,
  // the icon is born with a violet halo, a glint crosses the card and the title is uncovered from the left.
  gog: {
    enter: [
      ["star1","opacity",[[0,0],[180,1,"quad-out"],[480,1],[860,0,"cubic-in"]]],
      ["star2","opacity",[[0,0],[90,0],[270,1,"quad-out"],[480,1],[860,0,"cubic-in"]]],
      ["star3","opacity",[[0,0],[180,0],[360,1,"quad-out"],[480,1],[860,0,"cubic-in"]]],
      ["star4","opacity",[[0,0],[270,0],[450,1,"quad-out"],[480,1],[860,0,"cubic-in"]]],
      ["star1","--ph-sx",[[0,0],[180,1.7,"quad-out"],[300,1,"quad-out"]]],
      ["star1","--ph-sy",[[0,0],[180,1.7,"quad-out"],[300,1,"quad-out"]]],
      ["star2","--ph-sx",[[90,0],[270,1.7,"quad-out"],[390,1,"quad-out"]]],
      ["star2","--ph-sy",[[90,0],[270,1.7,"quad-out"],[390,1,"quad-out"]]],
      ["star3","--ph-sx",[[180,0],[360,1.7,"quad-out"],[480,1,"quad-out"]]],
      ["star3","--ph-sy",[[180,0],[360,1.7,"quad-out"],[480,1,"quad-out"]]],
      ["star4","--ph-sx",[[270,0],[450,1.7,"quad-out"],[570,1,"quad-out"]]],
      ["star4","--ph-sy",[[270,0],[450,1.7,"quad-out"],[570,1,"quad-out"]]],
      ["star1","--ph-x",[[480,0],[860,-77,"cubic-in"]]], ["star1","--ph-y",[[480,0],[860,26,"cubic-in"]]],
      ["star2","--ph-x",[[480,0],[860,-225,"cubic-in"]]], ["star2","--ph-y",[[480,0],[860,18,"cubic-in"]]],
      ["star3","--ph-x",[[480,0],[860,-151,"cubic-in"]]], ["star3","--ph-y",[[480,0],[860,-30,"cubic-in"]]],
      ["star4","--ph-x",[[480,0],[860,-273,"cubic-in"]]], ["star4","--ph-y",[[480,0],[860,-22,"cubic-in"]]],
      ["surface","opacity",[[640,0],[1060,1,"quad-out"]]],
      ["art","opacity",[[760,0],[940,1,"quad-out"]]],
      ["art","--ph-sx",[[760,0.2],[1100,1.08,"back-out"],[1280,1,"quad-out"]]],
      ["art","--ph-sy",[[760,0.2],[1100,1.08,"back-out"],[1280,1,"quad-out"]]],
      ["ring","opacity",[[0,0],[839,0],[840,0.85],[1540,0,"quad-out"]]],
      ["ring","--ph-sx",[[840,1],[1540,1.45,"quint-out"]]],
      ["ring","--ph-sy",[[840,1],[1540,1.45,"quint-out"]]],
      ["sweep","--ph-x",[[880,-110],[1580,450,"cubic-out"]]],
      ["sweep","opacity",[[0,0],[880,0],[1000,0.46,"quad-out"],[1400,0.2],[1580,0,"quad-out"]]],
      // The title comes letter by letter and the line under it rises after it: notifications.css (--chars-at).
    ],
    exit: [
      ["copy","opacity",[[0,null],[150,0,"cubic-in"]]],
      ["copy","--ph-x",[[0,null],[200,-8,"cubic-in"]]],
      ["art","--ph-sx",[[50,null],[260,0.9,"cubic-in"]]],
      ["art","--ph-sy",[[50,null],[260,0.9,"cubic-in"]]],
      ["surface","--ph-x",[[0,null],[300,18,"cubic-in"]]],
      ["surface","opacity",[[30,null],[310,0,"cubic-in"]]],
    ],
  },
  epic: {
    enter: [
      ["art","opacity",[[0,0],[180,1,"quad-out"]]],
      ["art","--ph-sx",[[0,0.78],[280,1.08,"back-out"],[450,1,"quad-out"]]],
      ["art","--ph-sy",[[0,0.78],[280,1.08,"back-out"],[450,1,"quad-out"]]],
      ["art","--ph-x",[[200,0],[550,-204,"quint-out"]]],
      ["surface","opacity",[[480,0],[600,1,"quad-out"]]],
      ["surface","--ph-sx",[[480,0.06],[770,1,"quint-out"]]],
      ["copy","opacity",[[600,0],[810,1,"quad-out"]]],
    ],
    exit: [
      ["copy","opacity",[[0,null],[150,0,"cubic-in"]]],
      ["surface","--ph-sx",[[100,null],[340,0.06,"cubic-in"]]],
      ["surface","opacity",[[220,null],[350,0,"cubic-in"]]],
      ["art","--ph-x",[[320,null],[620,0,"cubic-in"]]],
      ["art","--ph-sx",[[420,null],[610,0.9,"cubic-in"]]],
      ["art","--ph-sy",[[420,null],[610,0.9,"cubic-in"]]],
      ["art","opacity",[[510,null],[680,0,"cubic-in"]]],
    ],
  },
  // «Biscotto» (Andrea's choice, 15 Dec), Material 3 Expressive: the icon is born inside Material's cookie in the
  // accent colour, turns and becomes the tile; the pill opens out of it on a real spring; the title comes letter by letter.
  android16: {
    enter: [
      ["art","opacity",[[0,0],[495,1],[900,1]],EASE],
      ["art","--ph-sx",[[0,0.2],[495,1.12],[900,1]],EASE],
      ["art","--ph-sy",[[0,0.2],[495,1.12],[900,1]],EASE],
      ["art","--ph-rz",[[0,-150],[495,-30],[900,0]],EASE],
      ["art","clip-path",[[0,M3_COOKIE],[495,M3_COOKIE],[900,M3_TILE]],EASE],
      ["art","background-color",[[0,"var(--accent)"],[495,"var(--accent)"],[900,"var(--m3-tile)"]],EASE],
      ["art","color",[[0,"var(--m3-on)"],[495,"var(--m3-on)"],[900,"var(--accent)"]],EASE],
      ["surface","opacity",[[380,0],[540,1]]],
      ["surface","--ph-sx",[[380,0.15],[1280,1]],M3_SPRING],
    ],
    exit: [
      ["copy","opacity",[[0,null],[150,0,"cubic-in"]]],
      ["surface","--ph-sx",[[100,null],[450,0.12,"quint-in"]]],
      ["art","--ph-sx",[[250,null],[520,0.82,"cubic-in"]]],
      ["art","--ph-sy",[[250,null],[520,0.82,"cubic-in"]]],
      ["surface","opacity",[[330,null],[490,0,"cubic-in"]]],
      ["art","opacity",[[340,null],[520,0,"cubic-in"]]],
    ],
  },
  // «Respiro» 3A (Andrea's choice, 15 Dec): the accent ring draws itself first, out of nothing; then the card
  // tips forward, the icon comes in, the ring pulses outwards and the two lines rise one after the other.
  glass: {
    enter: [
      ["ringpath","--ph-draw",[[0,1],[650,0,"cubic-in-out"]]],
      ["ringpath","opacity",[[0,0],[650,1,"quad-out"]]],
      ["ring","opacity",[[0,1],[950,1],[1700,0,"quint-out"]]],
      ["ring","--ph-sx",[[950,1],[1700,1.9,"quint-out"]]],
      ["ring","--ph-sy",[[950,1],[1700,1.9,"quint-out"]]],
      ["surface","opacity",[[450,0],[1050,1,"quint-out"]]],
      ["surface","--ph-rx",[[450,-55],[1050,0,"quint-out"]]],
      ["surface","--ph-sx",[[450,0.92],[1050,1,"quint-out"]]],
      ["surface","--ph-sy",[[450,0.92],[1050,1,"quint-out"]]],
      ["art","opacity",[[620,0],[800,1,"quad-out"]]],
      ["art","--ph-sx",[[620,0.7],[940,1.08,"back-out"],[1140,1,"quad-out"]]],
      ["art","--ph-sy",[[620,0.7],[940,1.08,"back-out"],[1140,1,"quad-out"]]],
      ["title","opacity",[[880,0],[1300,1,"quint-out"]]],
      ["title","--ph-y",[[880,16],[1300,0,"quint-out"]]],
      ["detail","opacity",[[970,0],[1390,1,"quint-out"]]],
      ["detail","--ph-y",[[970,16],[1390,0,"quint-out"]]],
    ],
    exit: [
      ["detail","opacity",[[0,null],[140,0,"cubic-in"]]],
      ["title","opacity",[[40,null],[190,0,"cubic-in"]]],
      ["ring","opacity",[[0,null],[120,0,"cubic-in"]]],
      ["art","--ph-sx",[[100,null],[360,0.7,"cubic-in"]]],
      ["art","--ph-sy",[[100,null],[360,0.7,"cubic-in"]]],
      ["art","opacity",[[160,null],[360,0,"cubic-in"]]],
      ["surface","--ph-rx",[[150,null],[520,-40,"cubic-in"]]],
      ["surface","opacity",[[200,null],[520,0,"cubic-in"]]],
    ],
  },
};
