"use client";

import { Check, Download, Loader2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

type DownloadStatus = "idle" | "downloading" | "downloaded" | "complete";

interface DownloadButtonProps {
  label: string;
  sizeLabel: string;
  href: string;
  filename: string;
  variant?: "primary" | "secondary";
}

export function DownloadButton({
  label,
  sizeLabel,
  href,
  filename,
  variant = "primary",
}: DownloadButtonProps) {
  const [status, setStatus] = useState<DownloadStatus>("idle");
  const [progress, setProgress] = useState(0);
  const timers = useRef<number[]>([]);

  useEffect(() => {
    const activeTimers = timers.current;
    return () => {
      for (const id of activeTimers) {
        window.clearInterval(id);
        window.clearTimeout(id);
      }
    };
  }, []);

  const triggerFileDownload = () => {
    const a = document.createElement("a");
    a.href = href;
    a.download = filename;
    a.rel = "noreferrer";
    document.body.appendChild(a);
    a.click();
    a.remove();
  };

  const handleClick = () => {
    if (status !== "idle") return;

    triggerFileDownload();

    const prefersReduced =
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;

    if (prefersReduced) {
      setStatus("downloaded");
      timers.current.push(
        window.setTimeout(() => {
          setStatus("idle");
        }, 1600),
      );
      return;
    }

    setStatus("downloading");
    setProgress(0);

    const intervalId = window.setInterval(() => {
      setProgress((prev) => {
        if (prev >= 100) {
          window.clearInterval(intervalId);
          setStatus("downloaded");
          return 100;
        }
        return prev + 10;
      });
    }, 120);
    timers.current.push(intervalId);

    timers.current.push(
      window.setTimeout(() => {
        setStatus("complete");
      }, 2200),
      window.setTimeout(() => {
        setStatus("idle");
        setProgress(0);
      }, 2500),
    );
  };

  const isPrimary = variant === "primary";

  return (
    <button
      type="button"
      onClick={handleClick}
      className={`relative flex w-full cursor-pointer items-center justify-between overflow-hidden rounded-lg px-4 py-3 font-mono text-sm font-semibold transition-all duration-300 ${
        isPrimary
          ? "bg-[var(--accent-primary)] text-white hover:shadow-lg"
          : "border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)] hover:border-[var(--border-strong)]"
      }`}
    >
      {/* Animated progress fill */}
      {status === "downloading" && (
        <span
          aria-hidden="true"
          className={`pointer-events-none absolute inset-y-0 left-0 transition-all duration-150 ${
            isPrimary ? "bg-white/20" : "bg-[var(--accent-primary)]/20"
          }`}
          style={{ width: `${progress}%` }}
        />
      )}

      <span className="relative z-10 flex min-w-0 items-center gap-2">
        {status === "idle" && <Download className="h-4 w-4 shrink-0" />}
        {status === "downloading" && <Loader2 className="h-4 w-4 shrink-0 animate-spin" />}
        {(status === "downloaded" || status === "complete") && (
          <Check className="h-4 w-4 shrink-0" />
        )}

        <span className="truncate">
          {status === "idle" && label}
          {status === "downloading" && `Downloading... ${progress}%`}
          {(status === "downloaded" || status === "complete") && "Download Started"}
        </span>
      </span>

      <span className="relative z-10 shrink-0 pl-2 text-xs opacity-85">{sizeLabel}</span>
    </button>
  );
}
