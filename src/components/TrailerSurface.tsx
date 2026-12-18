import { useState, type ComponentProps, type CSSProperties, type Ref } from "react";

type Props = Omit<ComponentProps<"video">, "ref"> & {
  videoRef: Ref<HTMLVideoElement>;
  backdrop?: boolean;
  shown?: boolean;
};

/** Use the decoded video size, including a change of representation during playback. */
export function TrailerSurface({ videoRef, backdrop, shown, onLoadedMetadata, onResize, onEmptied, className = "", ...props }: Props) {
  const [dimensions, setDimensions] = useState<{ width: number; height: number }>();
  const measure = (video: HTMLVideoElement) => {
    const width = video.videoWidth;
    const height = video.videoHeight;
    if (!width || !height) return;
    setDimensions((old) => old?.width === width && old.height === height ? old : { width, height });
  };
  const crt = !!dimensions && dimensions.height < 720;
  return <div className={`trailer-surface${backdrop ? " bg-trailer-layer" : " trailer-fit"}${shown ? " is-shown" : ""}`}
    data-crt={crt || undefined} style={crt ? { "--trailer-ratio": dimensions.width / dimensions.height } as CSSProperties : undefined}>
    <video {...props} className={className} ref={videoRef}
      onLoadedMetadata={(event) => { measure(event.currentTarget); onLoadedMetadata?.(event); }}
      onResize={(event) => { measure(event.currentTarget); onResize?.(event); }}
      onEmptied={(event) => { setDimensions(undefined); onEmptied?.(event); }} />
    {crt && <span className="trailer-crt-lines" aria-hidden="true" />}
  </div>;
}
