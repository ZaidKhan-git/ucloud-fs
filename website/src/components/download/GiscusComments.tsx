"use client";

import Giscus from "@giscus/react";
import { useEffect, useState } from "react";
import { REPO_URL } from "@/data/ucloud-spec";

const REPO_ID = process.env.NEXT_PUBLIC_GISCUS_REPO_ID ?? "";
const CATEGORY = process.env.NEXT_PUBLIC_GISCUS_CATEGORY ?? "General";
const CATEGORY_ID = process.env.NEXT_PUBLIC_GISCUS_CATEGORY_ID ?? "";

export function GiscusComments() {
  const [theme, setTheme] = useState<"dark" | "light">("dark");

  useEffect(() => {
    const sync = () => {
      setTheme(document.documentElement.getAttribute("data-theme") === "light" ? "light" : "dark");
    };
    sync();
    const obs = new MutationObserver(sync);
    obs.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    return () => obs.disconnect();
  }, []);

  return (
    <section id="community" className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-6">
      <h2 className="text-base font-bold text-[var(--text-primary)]">
        Community Help &amp; Q&amp;A (GitHub Discussions)
      </h2>
      <p className="mt-1 mb-4 text-xs text-[var(--text-secondary)]">
        Ask installation questions or browse threads synced directly with{" "}
        <a href={`${REPO_URL}/discussions`} target="_blank" rel="noreferrer" className="text-[var(--accent-primary)] underline">
          ZaidKhan-git/ucloud-fs Discussions
        </a>
        .
      </p>

      {REPO_ID && CATEGORY_ID ? (
        <Giscus
          repo="ZaidKhan-git/ucloud-fs"
          repoId={REPO_ID}
          category={CATEGORY}
          categoryId={CATEGORY_ID}
          mapping="pathname"
          reactionsEnabled="1"
          emitMetadata="0"
          inputPosition="top"
          theme={theme}
          lang="en"
          loading="lazy"
        />
      ) : (
        <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-4 text-xs text-[var(--text-secondary)]">
          Giscus inline widget activates once GitHub Discussions is enabled and{" "}
          <code className="font-mono">NEXT_PUBLIC_GISCUS_REPO_ID</code> /{" "}
          <code className="font-mono">NEXT_PUBLIC_GISCUS_CATEGORY_ID</code> are set.
        </div>
      )}
    </section>
  );
}
