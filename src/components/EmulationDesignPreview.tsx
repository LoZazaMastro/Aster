import { useId, useLayoutEffect, useState, type CSSProperties } from "react";
import "./emulation-design-preview.css";

type GraphicsMode = "original" | "sharp" | "max";
type PreviewOption = GraphicsMode | "widescreen" | "crt";

type Appearance = { mode: GraphicsMode; widescreen: boolean; crt: boolean };
type Frames = { current: Appearance; previous: Appearance | null; sequence: number };

const capture = import.meta.env.BASE_URL + "emulation-preview/warzone-2100.jpg";

function PreviewPicture({ appearance, previous = false }: { appearance: Appearance; previous?: boolean }) {
  return <div className="emulation-preview-picture" data-mode={appearance.mode}
    data-wide={appearance.widescreen || undefined} data-crt={appearance.crt || undefined} data-previous={previous || undefined}>
    <div className="emulation-preview-image">
      <img src={capture} alt="" draggable={false} width={640} height={480} decoding="async" />
    </div>
  </div>;
}

export function EmulationGraphicsPreview({ mode, widescreen, crt, previewOption }: Appearance & {
  previewOption?: PreviewOption;
}) {
  const shownMode = previewOption && previewOption !== "widescreen" && previewOption !== "crt" ? previewOption : mode;
  const shownWidescreen = previewOption === "widescreen" || widescreen;
  const shownCrt = previewOption === "crt" || crt;
  const [frames, setFrames] = useState<Frames>(() => ({
    current: { mode: shownMode, widescreen: shownWidescreen, crt: shownCrt }, previous: null, sequence: 0,
  }));
  const filterId = useId();

  useLayoutEffect(() => {
    setFrames((last) => {
      const current = last.current;
      if (current.mode === shownMode && current.widescreen === shownWidescreen && current.crt === shownCrt) return last;
      return {
        current: { mode: shownMode, widescreen: shownWidescreen, crt: shownCrt },
        previous: current,
        sequence: last.sequence + 1,
      };
    });
  }, [shownMode, shownWidescreen, shownCrt]);

  return (
    <div className="emulation-graphics-preview" data-mode={shownMode} data-wide={shownWidescreen || undefined}
      data-crt={shownCrt || undefined} data-preview-option={previewOption} aria-hidden="true"
      style={{ "--emulation-sharp": "url(#" + filterId + "-sharp)", "--emulation-max": "url(#" + filterId + "-max)" } as CSSProperties}>
      <svg className="emulation-preview-filter" focusable="false">
        <defs>
          <filter id={filterId + "-sharp"} colorInterpolationFilters="sRGB">
            <feConvolveMatrix order="3" edgeMode="duplicate" preserveAlpha kernelMatrix="0 -.1 0 -.1 1.4 -.1 0 -.1 0" />
          </filter>
          <filter id={filterId + "-max"} colorInterpolationFilters="sRGB">
            <feConvolveMatrix order="3" edgeMode="duplicate" preserveAlpha kernelMatrix="0 -.23 0 -.23 1.92 -.23 0 -.23 0" />
          </filter>
        </defs>
      </svg>
      {frames.previous && <PreviewPicture appearance={frames.previous} previous />}
      <div className="emulation-preview-reveal" data-wipe={frames.previous ? true : undefined}
        key={frames.sequence} onAnimationEnd={(event) => {
          if (event.target !== event.currentTarget) return;
          setFrames((last) => last.sequence === frames.sequence ? { ...last, previous: null } : last);
        }}>
        <div className="emulation-preview-adjusted">
          <PreviewPicture appearance={frames.current} />
        </div>
      </div>
    </div>
  );
}
