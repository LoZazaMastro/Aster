import { isTauri } from "./api";

// Sample Stremio for `npm run dev`, in the browser only: with localStorage "aster.mockStremio" set,
// the Stremio tab reads catalogs, titles, sources and downloads from mockStremio.ts instead of the network
// and the native torrent engine. "slow" answers late, to see the loading states. Never part of a release.
export const stremioMock = import.meta.env.DEV && !isTauri && typeof localStorage !== "undefined"
  && !!localStorage.getItem("aster.mockStremio") && localStorage.getItem("aster.mockStremio") !== "0"
  ? import("./mockStremio") : null;
