function BatteryBolt({ framed }: { framed: boolean }) {
  return <svg className="battery-bolt" viewBox={framed ? "0 0 23 24" : "0 0 24 24"} aria-hidden="true"><path d="M13 2 4 14h7l-1 8 9-12h-7z" /></svg>;
}

export function BatteryMeter({ fill, charging, framed = false }: { fill: number | null; charging: boolean; framed?: boolean }) {
  const level = fill === null ? null : <span className="battery-fill" style={{ width: `${fill}%` }} />;
  return (
    <span className="battery-body" aria-hidden="true">
      {framed ? <span className="battery-track">{level}</span> : level}
      {charging && <BatteryBolt framed={framed} />}
    </span>
  );
}
