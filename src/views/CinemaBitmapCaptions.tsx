import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { bitmapSubtitles, type BitmapFrame } from "../cinemaTranscode";

type Props = {
  video: RefObject<HTMLVideoElement | null>;
  jobId?: string;
  url: string;
  ordinal: number;
  time: number;
  /** Bottom of the subtitles above the bottom of the screen, in % of its height: fixed, the controls don't move it. */
  position: number;
  onError: (reason: string) => void;
};

export function CinemaBitmapCaptions({ video, jobId, url, ordinal, time, position, onError }: Props) {
  const start = Math.max(0, Math.floor((time + 8) / 30) * 30);
  const [window, setWindow] = useState<{ start: number; frames: BitmapFrame[] }>();
  const reported = useRef(false);
  const handleError = useRef(onError);
  handleError.current = onError;
  useEffect(() => {
    let active = true;
    void bitmapSubtitles(jobId ? { jobId } : { url }, ordinal, start).then(frames => {
      if (active) setWindow({ start, frames });
    }).catch((error) => {
      if (active && !reported.current) {
        reported.current = true;
        handleError.current(String(error).slice(0, 160));
      }
    });
    return () => { active = false; };
  }, [jobId, url, ordinal, start]);

  const [area, setArea] = useState({ left: 0, top: 0, width: 0, height: 0, bottom: 0, margin: 0 });
  useLayoutEffect(() => {
    const element = video.current;
    if (!element) return;
    function layout() {
      if (!element?.videoWidth || !element.videoHeight) return;
      const bounds = element.getBoundingClientRect();
      const scale = Math.min(bounds.width / element.videoWidth, bounds.height / element.videoHeight);
      const width = element.videoWidth * scale;
      const height = element.videoHeight * scale;
      const margin = bounds.height * .035;
      setArea({ left: (bounds.width - width) / 2, top: (bounds.height - height) / 2, width, height,
        bottom: bounds.height * (1 - Math.max(0, Math.min(60, position)) / 100), margin });
    }
    layout();
    const observer = new ResizeObserver(layout);
    observer.observe(element);
    element.addEventListener("resize", layout);
    return () => {
      observer.disconnect();
      element.removeEventListener("resize", layout);
    };
  }, [video, position]);

  let picture: BitmapFrame["image"] = null;
  if (window && time >= Math.max(0, window.start - 30) && time < window.start + 45) {
    for (const frame of window.frames) {
      if (frame.at > time) break;
      picture = frame.image;
    }
  }
  if (!picture || !area.width) return null;
  const height = picture.height * area.height;
  return <img aria-hidden="true" alt="" className="cinema-bitmap-caption" src={`data:image/png;base64,${picture.png}`}
    style={{ width: picture.width * area.width, height, left: area.left + picture.x * area.width,
      top: Math.max(area.margin, Math.min(area.top + picture.y * area.height, area.bottom - height)) }} />;
}
