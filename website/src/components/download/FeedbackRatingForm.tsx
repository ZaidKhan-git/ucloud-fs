"use client";

import HCaptcha from "@hcaptcha/react-hcaptcha";
import { Star } from "lucide-react";
import { useState, type FormEvent } from "react";
import { REPO_URL } from "@/data/ucloud-spec";

const WEB3FORMS_KEY = process.env.NEXT_PUBLIC_WEB3FORMS_KEY ?? "";
const HCAPTCHA_SITEKEY = process.env.NEXT_PUBLIC_HCAPTCHA_SITEKEY ?? "";

export function FeedbackRatingForm() {
  const [rating, setRating] = useState(5);
  const [message, setMessage] = useState("");
  const [email, setEmail] = useState("");
  const [captchaToken, setCaptchaToken] = useState<string | null>(null);
  const [status, setStatus] = useState<"idle" | "submitting" | "sent" | "error">("idle");

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!WEB3FORMS_KEY) return;
    if (HCAPTCHA_SITEKEY && !captchaToken) return;

    setStatus("submitting");
    try {
      const res = await fetch("https://api.web3forms.com/submit", {
        method: "POST",
        headers: { "Content-Type": "application/json", Accept: "application/json" },
        body: JSON.stringify({
          access_key: WEB3FORMS_KEY,
          subject: `UcloudFS Feedback (${rating}/5 stars)`,
          rating: `${rating}/5`,
          email: email || undefined,
          message,
          ...(captchaToken ? { "h-captcha-response": captchaToken } : {}),
        }),
      });
      setStatus(res.ok ? "sent" : "error");
      if (res.ok) setMessage("");
    } catch {
      setStatus("error");
    }
  };

  return (
    <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-6">
      <h2 className="text-base font-bold text-[var(--text-primary)]">
        Rate &amp; Send Feedback (No Login Required)
      </h2>
      <p className="mt-1 text-xs text-[var(--text-secondary)]">
        Sent privately to the maintainer via Web3Forms. Prefer public tracking?{" "}
        <a
          href={`${REPO_URL}/issues/new/choose`}
          target="_blank"
          rel="noreferrer"
          className="text-[var(--accent-primary)] underline"
        >
          Open a GitHub Issue
        </a>
        .
      </p>

      {!WEB3FORMS_KEY ? (
        <div className="mt-4 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-4 text-xs text-[var(--text-secondary)]">
          Direct form submission is not configured yet (set{" "}
          <code className="font-mono">NEXT_PUBLIC_WEB3FORMS_KEY</code>). Use{" "}
          <a
            href={`${REPO_URL}/discussions`}
            target="_blank"
            rel="noreferrer"
            className="text-[var(--accent-primary)] underline"
          >
            GitHub Discussions
          </a>{" "}
          or{" "}
          <a
            href={`${REPO_URL}/issues/new/choose`}
            target="_blank"
            rel="noreferrer"
            className="text-[var(--accent-primary)] underline"
          >
            GitHub Issues
          </a>{" "}
          to share feedback.
        </div>
      ) : status === "sent" ? (
        <div className="mt-4 rounded-lg bg-[var(--tint-success)] p-4 text-sm font-medium text-[var(--status-success)]">
          Thanks for rating UcloudFS {rating}/5! Your feedback has been sent.
        </div>
      ) : (
        <form onSubmit={handleSubmit} className="mt-4 space-y-3">
          <div className="flex items-center gap-1.5" role="radiogroup" aria-label="Star rating">
            {[1, 2, 3, 4, 5].map((n) => (
              <button
                key={n}
                type="button"
                onClick={() => setRating(n)}
                aria-label={`${n} star${n > 1 ? "s" : ""}`}
                className="cursor-pointer p-1"
              >
                <Star
                  className={`h-5 w-5 ${
                    n <= rating ? "fill-[#FFDE03] text-[#FFDE03]" : "text-[var(--text-muted)]"
                  }`}
                />
              </button>
            ))}
            <span className="ml-2 font-mono text-xs text-[var(--text-secondary)]">{rating}/5</span>
          </div>

          <input
            type="email"
            value={email}
            onChange={(e) => setEmail(e.target.value)}
            placeholder="Optional email for reply"
            className="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-shell)] px-3 py-2 text-sm text-[var(--text-primary)] placeholder:text-[var(--text-muted)]"
          />

          <textarea
            required
            rows={3}
            value={message}
            onChange={(e) => setMessage(e.target.value)}
            placeholder="Share feedback, feature ideas, or Windows setup issues..."
            className="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-shell)] px-3 py-2 text-sm text-[var(--text-primary)] placeholder:text-[var(--text-muted)]"
          />

          {HCAPTCHA_SITEKEY && (
            <HCaptcha sitekey={HCAPTCHA_SITEKEY} onVerify={(token) => setCaptchaToken(token)} />
          )}

          {status === "error" && (
            <p className="text-xs text-[var(--status-danger)]">
              Submission failed or monthly quota reached. Please use{" "}
              <a
                href={`${REPO_URL}/discussions`}
                target="_blank"
                rel="noreferrer"
                className="underline"
              >
                GitHub Discussions
              </a>
              .
            </p>
          )}

          <button
            type="submit"
            disabled={status === "submitting" || (Boolean(HCAPTCHA_SITEKEY) && !captchaToken)}
            className="cursor-pointer rounded-lg bg-[var(--accent-primary)] px-4 py-2 text-xs font-semibold text-white transition-opacity hover:opacity-90 disabled:opacity-50"
          >
            {status === "submitting" ? "Sending..." : "Submit Feedback"}
          </button>
        </form>
      )}
    </section>
  );
}
