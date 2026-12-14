'use client';

import Link from 'next/link';
import { usePathname } from 'next/navigation';
import { useState } from 'react';
import {
  Activity,
  Bot,
  CandlestickChart,
  Layers,
  ShieldCheck,
  Wallet,
} from 'lucide-react';
import { CopilotDrawer } from './CopilotDrawer';

const NAV_ITEMS = [
  { href: '/', label: 'Live Terminal', icon: Layers },
  { href: '/replay', label: 'Nov 2026 Replay', icon: CandlestickChart },
  { href: '/trade', label: 'Paper Trade', icon: Wallet },
  { href: '/health', label: 'Health & DB', icon: Activity },
];

export function LobShell({ children }: { children: React.ReactNode }) {
  const pathname = usePathname();
  const [copilotOpen, setCopilotOpen] = useState(false);

  return (
    <div className="min-h-screen bg-[#06090f] text-slate-100">
      <header className="sticky top-0 z-40 border-b border-white/[0.08] bg-[#06090f]/90 backdrop-blur-md">
        <div className="mx-auto flex max-w-[1440px] flex-wrap items-center justify-between gap-3 px-4 py-2.5 sm:px-6">
          <div className="flex items-center gap-4">
            <Link href="/" className="flex items-center gap-2.5">
              <div className="flex h-8 w-8 items-center justify-center rounded-lg border border-emerald-500/35 bg-gradient-to-br from-emerald-500/20 to-cyan-500/15 font-mono text-xs font-bold text-emerald-300">
                LB
              </div>
              <div>
                <span className="text-sm font-semibold tracking-tight text-white">
                  LOBLab
                </span>
                <span className="ml-2 hidden rounded border border-cyan-500/30 bg-cyan-500/10 px-1.5 py-0.5 font-mono text-[10px] text-cyan-300 sm:inline-block">
                  SPOT MICROSTRUCTURE
                </span>
              </div>
            </Link>

            <nav className="hidden items-center gap-1 md:flex" aria-label="Main navigation">
              {NAV_ITEMS.map((item) => {
                const Icon = item.icon;
                const active = pathname === item.href;
                return (
                  <Link
                    key={item.href}
                    href={item.href}
                    className={`flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                      active
                        ? 'border border-white/15 bg-white/[0.08] text-white'
                        : 'text-slate-400 hover:bg-white/[0.04] hover:text-slate-200'
                    }`}
                  >
                    <Icon className="h-3.5 w-3.5" />
                    <span>{item.label}</span>
                  </Link>
                );
              })}
            </nav>
          </div>

          <div className="flex items-center gap-2">
            <span className="hidden items-center gap-1.5 rounded-full border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 font-mono text-[10px] text-emerald-300 sm:inline-flex">
              <ShieldCheck className="h-3 w-3" />
              PAPER SIM ONLY · REAL DATA
            </span>
            <button
              type="button"
              onClick={() => setCopilotOpen(true)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-cyan-500/35 bg-cyan-500/10 px-3 py-1.5 text-xs font-medium text-cyan-200 transition hover:border-cyan-400/50 hover:bg-cyan-500/20"
            >
              <Bot className="h-3.5 w-3.5" />
              <span>Quant Copilot</span>
            </button>
          </div>
        </div>

        {/* Mobile bottom-strip nav */}
        <nav
          className="flex items-center gap-1 overflow-x-auto border-t border-white/[0.06] px-3 py-1.5 md:hidden"
          aria-label="Mobile navigation"
        >
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon;
            const active = pathname === item.href;
            return (
              <Link
                key={item.href}
                href={item.href}
                className={`flex shrink-0 items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium ${
                  active
                    ? 'bg-white/10 text-white'
                    : 'text-slate-400 hover:text-slate-200'
                }`}
              >
                <Icon className="h-3.5 w-3.5" />
                <span>{item.label}</span>
              </Link>
            );
          })}
        </nav>
      </header>

      <main className="mx-auto max-w-[1440px] px-4 py-5 sm:px-6">{children}</main>

      <CopilotDrawer open={copilotOpen} onClose={() => setCopilotOpen(false)} />
    </div>
  );
}
