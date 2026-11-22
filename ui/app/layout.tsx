import type { Metadata } from "next";
import { Geist, Geist_Mono } from "next/font/google";
import "./globals.css";

const geistSans = Geist({
  variable: "--font-geist-sans",
  subsets: ["latin"],
});

const geistMono = Geist_Mono({
  variable: "--font-geist-mono",
  subsets: ["latin"],
});

export const metadata: Metadata = {
  title: "relie | Life & Project Orchestrator",
  description: "Autonomous life command center and AI assistant",
};

export default function RootLayout({ children }: LayoutProps<"/">) {
  return (
    <html
      lang="en"
      className={`${geistSans.variable} ${geistMono.variable} h-full antialiased`}
      suppressHydrationWarning
    >
      <head>
        {/* Apply the saved theme before first paint (Settings → Theme), so there's no beige flash. */}
        <script dangerouslySetInnerHTML={{ __html: "try{var p=location.pathname;if(p.indexOf('/island')===0||p.indexOf('/overlay')===0)document.documentElement.classList.add('transparent-window');var t=localStorage.getItem('relie-theme');if(t)document.documentElement.dataset.theme=t}catch(e){}" }} />
      </head>
      <body className="min-h-full flex flex-col">{children}</body>
    </html>
  );
}
