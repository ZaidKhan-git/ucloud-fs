"use client";

import { useRouter } from "next/navigation";
import type { MouseEvent, ReactNode } from "react";
import { useShatter } from "./ShatterProvider";

interface ShatterDownloadButtonProps {
  children: ReactNode;
  className?: string;
}

export function ShatterDownloadButton({ children, className }: ShatterDownloadButtonProps) {
  const router = useRouter();
  const { triggerShatter } = useShatter();

  const handleClick = (e: MouseEvent<HTMLButtonElement>) => {
    const prefersReduced =
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;

    if (!prefersReduced) {
      const rect = e.currentTarget.getBoundingClientRect();
      const fromPointer = e.detail > 0;
      const x = fromPointer ? e.clientX : rect.left + rect.width / 2;
      const y = fromPointer ? e.clientY : rect.top + rect.height / 2;
      triggerShatter(x, y);
    }

    router.push("/download");
  };

  return (
    <button type="button" onClick={handleClick} className={className}>
      {children}
    </button>
  );
}
