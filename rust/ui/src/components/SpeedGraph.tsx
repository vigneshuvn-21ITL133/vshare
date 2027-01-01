import type { ThroughputSample } from "../throughput";

/** A line of the last minute of measured speed. Draws nothing until there are two samples. */
export function SpeedGraph({ samples, label }: { samples: ThroughputSample[]; label: string }) {
  const width = 300;
  const height = 64;
  if (samples.length < 2) {
    return <div className="graph-empty" role="img" aria-label={label} />;
  }
  const start = samples[0].at;
  const span = Math.max(samples[samples.length - 1].at - start, 1);
  const top = Math.max(...samples.map((sample) => sample.speed), 1) * 1.15;
  const points = samples.map((sample) => {
    const x = ((sample.at - start) / span) * width;
    const y = height - (sample.speed / top) * (height - 6) - 3;
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const area = `0,${height} ${points.join(" ")} ${width},${height}`;
  return (
    <svg className="graph" viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" role="img" aria-label={label}>
      <polygon points={area} className="graph-area" />
      <polyline points={points.join(" ")} className="graph-line" fill="none" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}
