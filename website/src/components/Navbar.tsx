"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { MorphicNavbar } from "./kokonutui/morphic-navbar";
import { ThemeToggle } from "./ThemeToggle";
import { ShatterDownloadButton } from "./shatter/ShatterDownloadButton";

const NAV_ITEMS = {
  "/": { name: "Home" },
  "/docs": { name: "Docs" },
  "/changelog": { name: "Changelog" },
  "/download#community": { name: "Community" },
};

const MOBILE_LINKS = [
  { href: "/", label: "Home" },
  { href: "/docs", label: "Docs" },
  { href: "/changelog", label: "Changelog" },
  { href: "/download#community", label: "Community" },
];

export function Navbar() {
  const pathname = usePathname();

  return (
    <header className="sticky top-0 z-40 border-b border-[var(--border-subtle)] bg-[var(--bg-panel)]/95 backdrop-blur-sm">
      <div className="mx-auto flex max-w-6xl items-center justify-between px-4 py-1.5 sm:px-6">
        <Link href="/" className="flex items-center gap-2.5 text-[var(--text-primary)]">
          {/* eslint-disable-next-line @next/next/no-img-element */}
          <img src="/assets/logo-mark.svg" alt="UcloudFS" width={44} height={44} className="h-9 w-9 sm:h-11 sm:w-11" />
          <span className="text-base font-bold tracking-tight">UcloudFS</span>
        </Link>

        <div className="hidden md:block">
          <MorphicNavbar items={NAV_ITEMS} defaultPath="/" className="py-1" />
        </div>

        <div className="flex items-center gap-2">
          <ThemeToggle />
          <ShatterDownloadButton className="cursor-pointer rounded-lg bg-[var(--accent-primary)] px-3.5 py-2 text-xs font-semibold text-white transition-opacity hover:opacity-90 sm:px-4">
            Download
          </ShatterDownloadButton>
        </div>
      </div>

      {/* Mobile navigation row */}
      <nav
        aria-label="Mobile"
        className="flex items-center justify-between gap-1 overflow-x-auto border-t border-[var(--border-subtle)] px-3 py-1 md:hidden"
      >
        {MOBILE_LINKS.map((item) => {
          const active = item.href === "/" ? pathname === "/" : pathname === item.href;
          return (
            <Link
              key={item.href}
              href={item.href}
              className={`shrink-0 rounded-md px-3 py-2 text-xs font-medium transition-colors ${
                active
                  ? "bg-[var(--bg-elevated)] text-[var(--accent-primary)]"
                  : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              }`}
            >
              {item.label}
            </Link>
          );
        })}
      </nav>
    </header>
  );
}
