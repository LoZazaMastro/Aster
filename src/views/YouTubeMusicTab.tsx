import { youtubeMusicService } from "../musicService";
import { SpotifyTab } from "./MediaTab";

/** YouTube Music in the tab Spotify has: the same pages, read from the other service. */
export function YouTubeMusicTab(props: { active: boolean; setHomeWaiting: (waiting: boolean) => void }) {
  return <SpotifyTab {...props} service={youtubeMusicService} />;
}
