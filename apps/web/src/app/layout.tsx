import type { Metadata } from 'next';
import { Geist, Geist_Mono } from 'next/font/google';
import { LobShell } from '@/components/LobShell';
import './globals.css';

const geistSans = Geist({
  variable: '--font-geist-sans',
  subsets: ['latin'],
});

const geistMono = Geist_Mono({
  variable: '--font-geist-mono',
  subsets: ['latin'],
});

export const metadata: Metadata = {
  title: 'LOBLab | Limit Order Book & Market Microstructure Platform',
  description:
    'Live Binance Spot L2 depth terminal, TimescaleDB/Neon historical replay, and transactional paper execution engine.',
};

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html lang="en" className={`${geistSans.variable} ${geistMono.variable} dark`}>
      <body className="min-h-screen bg-[#06090f] font-sans text-slate-100 antialiased">
        <LobShell>{children}</LobShell>
      </body>
    </html>
  );
}
