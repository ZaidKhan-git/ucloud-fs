import type { Metadata } from "next";
import { Open_Sans } from "next/font/google";
import "./globals.css";
import { ShatterProvider } from "@/components/shatter/ShatterProvider";
import { Navbar } from "@/components/Navbar";
import { Footer } from "@/components/Footer";
import { Analytics } from "@vercel/analytics/next";

const openSans = Open_Sans({
  variable: "--font-open-sans",
  subsets: ["latin"],
});

export const metadata: Metadata = {
  title: "UcloudFS — Multi-Cloud Virtual Filesystem & Command Deck",
  description:
    "Pool Google Drive, OneDrive, Dropbox, and S3-compatible buckets into a unified native Windows X:\\ drive backed by WinFsp with zero local disk caching.",
  icons: {
    icon: [
      { url: "/assets/logo-mark.svg", type: "image/svg+xml" },
      { url: "/favicon.ico", sizes: "any" },
    ],
    apple: "/assets/logo-mark.svg",
  },
};

const THEME_INIT_SCRIPT = `
(function() {
  try {
    var t = localStorage.getItem('ucloud-theme');
    document.documentElement.setAttribute('data-theme', t === 'light' ? 'light' : 'dark');
  } catch (e) {
    document.documentElement.setAttribute('data-theme', 'dark');
  }
})();
`;

export default function RootLayout({ children }: Readonly<{ children: React.ReactNode }>) {
  return (
    <html
      lang="en"
      data-theme="dark"
      suppressHydrationWarning
      className={`${openSans.variable} antialiased`}
    >
      <head>
        <script dangerouslySetInnerHTML={{ __html: THEME_INIT_SCRIPT }} />
      </head>
      <body className="flex min-h-screen flex-col bg-[var(--bg-shell)] text-[var(--text-primary)]">
        <ShatterProvider>
          <Navbar />
          <main className="min-w-0 flex-1">{children}</main>
          <Footer />
        </ShatterProvider>
        <Analytics />
      </body>
    </html>
  );
}
