import { createContext, type ReactNode, useContext, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { FilterRibbon, type FilterRibbonProps } from "./FilterRibbon";
import "./section-ribbon.css";

type RibbonTarget = {
  outlet: HTMLDivElement | null;
  setOutlet: (outlet: HTMLDivElement | null) => void;
};

const RibbonContext = createContext<RibbonTarget | null>(null);

export function SectionRibbonProvider({ children }: { children: ReactNode }) {
  const [outlet, setOutlet] = useState<HTMLDivElement | null>(null);
  const target = useMemo(() => ({ outlet, setOutlet }), [outlet]);
  return <RibbonContext.Provider value={target}>{children}</RibbonContext.Provider>;
}

export function SectionRibbonOutlet({ active }: { active: boolean }) {
  const target = useContext(RibbonContext);
  return <div ref={target?.setOutlet} className="section-ribbon-outlet" inert={!active} data-open={active} />;
}

type SectionRibbonProps<T extends string> = Omit<FilterRibbonProps<T>, "buttons" | "placement"> & {
  active: boolean;
  preserveSpace?: boolean;
};

export function SectionRibbon<T extends string>({ active, preserveSpace = true, ...props }: SectionRibbonProps<T>) {
  const outlet = useContext(RibbonContext)?.outlet;
  return <>
    {preserveSpace && <div className="filter-rail section-ribbon-spacer" aria-hidden="true" />}
    {active && outlet && createPortal(<FilterRibbon {...props} buttons={["lb", "rb"]} placement="topbar" />, outlet)}
  </>;
}
