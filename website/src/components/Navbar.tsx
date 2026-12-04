"use client";

import Link from "next/link";
import { MorphicNavbar } from "./kokonutui/morphic-navbar";
import { ThemeToggle } from "./ThemeToggle";
import { ShatterDownloadButton } from "./shatter/ShatterDownloadButton";

const NAV_ITEMS = {
  "/": { name: "Home" },
  "/docs": { name: "Docs" },
  "/changelog": { name: "Changelog" },
  "/download#community": { name: "Community" },
};

export function Navbar() {
  return (
    <header className="sticky top-0 z-40 border-b border-[var(--border-subtle)] bg-[var(--bg-panel)]/95 backdrop-blur-sm">
      <div className="mx-auto flex max-w-6xl items-center justify-between px-4 py-1.5 sm:px-6">
        <Link href="/" className="flex items-center gap-2.5 text-[var(--text-primary)]">
          {/* eslint-disable-next-line @next/next/no-img-element */}
          <img src="/assets/logo-mark.svg" alt="UcloudFS" width={44} height={44} className="h-11 w-11" />
          <span className="text-base font-bold tracking-tight">UcloudFS</span>
        </Link>

        <MorphicNavbar items={NAV_ITEMS} defaultPath="/" className="hidden py-1 md:flex" />

        <div className="flex items-center gap-2.5">
          <ThemeToggle />
          <ShatterDownloadButton className="cursor-pointer rounded-lg bg-[var(--accent-primary)] px-4 py-2 text-xs font-semibold text-white transition-opacity hover:opacity-90">
            Download
          </ShatterDownloadButton>
        </div>
      </div>
    </header>
  );
}
