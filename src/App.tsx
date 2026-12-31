import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";

type Metrics = {
  downloadBps: number;
  uploadBps: number;
  cpu: number;
  gpu: number | null;
  memory: number;
};

const empty: Metrics = {
  downloadBps: 0,
  uploadBps: 0,
  cpu: 0,
  gpu: null,
  memory: 0,
};

function formatSpeed(bps: number): { value: string; unit: string } {
  const n = Math.max(0, bps);
  if (n < 1024) {
    return { value: String(Math.round(n)), unit: "B/s" };
  }
  if (n < 1024 * 1024) {
    const kb = n / 1024;
    return { value: kb >= 100 ? kb.toFixed(0) : kb.toFixed(1), unit: "KB/s" };
  }
  if (n < 1024 * 1024 * 1024) {
    const mb = n / (1024 * 1024);
    return { value: mb >= 100 ? mb.toFixed(0) : mb.toFixed(1), unit: "MB/s" };
  }
  const gb = n / (1024 * 1024 * 1024);
  return { value: gb.toFixed(2), unit: "GB/s" };
}

function Ring({
  value,
  color,
  label,
}: {
  value: number | null;
  color: string;
  label: string;
}) {
  const size = 54;
  const stroke = 3.4;
  const radius = 20;
  const circumference = 2 * Math.PI * radius;
  const pct = value == null ? 0 : Math.max(0, Math.min(100, value));
  const dash = (pct / 100) * circumference;

  return (
    <div className="meter">
      <svg className="ring" width={size} height={size} viewBox={`0 0 ${size} ${size}`}>
        <circle
          cx={size / 2}
          cy={size / 2}
          r={radius}
          fill="none"
          stroke="var(--track)"
          strokeWidth={stroke}
        />
        {value != null && pct > 0 ? (
          <circle
            cx={size / 2}
            cy={size / 2}
            r={radius}
            fill="none"
            stroke={color}
            strokeWidth={stroke}
            strokeLinecap="round"
            strokeDasharray={`${dash} ${circumference - dash}`}
            transform={`rotate(-90 ${size / 2} ${size / 2})`}
          />
        ) : null}
        {value != null ? (
          <text
            x="50%"
            y="50%"
            textAnchor="middle"
            dominantBaseline="central"
            className="ring-value"
          >
            {Math.round(pct)}
          </text>
        ) : null}
      </svg>
      <span className="meter-label">{label}</span>
    </div>
  );
}

export default function App() {
  const [metrics, setMetrics] = useState<Metrics>(empty);

  useEffect(() => {
    let cancelled = false;
    let timer = 0;

    const tick = async () => {
      try {
        const next = await invoke<Metrics>("get_metrics");
        if (!cancelled) {
          setMetrics(next);
        }
      } catch {
        // Keep the last reading if a sample fails.
      }
      if (!cancelled) {
        timer = window.setTimeout(tick, 1000);
      }
    };

    timer = window.setTimeout(tick, 200);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, []);

  const down = formatSpeed(metrics.downloadBps);
  const up = formatSpeed(metrics.uploadBps);

  return (
    <main
      className="glass"
      data-tauri-drag-region
      onMouseDown={(event) => {
        if (event.button === 0) {
          void getCurrentWindow().startDragging();
        }
      }}
      onContextMenu={(event) => {
        event.preventDefault();
        void invoke("popup_exit_menu");
      }}
    >
      <section className="speeds" data-tauri-drag-region>
        <div className="download" data-tauri-drag-region>
          <span className="download-value">{down.value}</span>
          <span className="download-unit">{down.unit}</span>
        </div>
        <div className="upload" data-tauri-drag-region>
          <span className="upload-mark">上行</span>
          <span className="upload-value">{up.value}</span>
          <span className="upload-unit">{up.unit}</span>
        </div>
      </section>
      <section className="rings" data-tauri-drag-region>
        <Ring value={metrics.cpu} color="var(--cpu)" label="CPU" />
        <Ring value={metrics.gpu} color="var(--gpu)" label="GPU" />
        <Ring value={metrics.memory} color="var(--memory)" label="内存" />
      </section>
    </main>
  );
}
