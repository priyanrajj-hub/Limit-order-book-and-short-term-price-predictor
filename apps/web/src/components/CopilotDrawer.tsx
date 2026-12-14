'use client';

import { useMemo, useState } from 'react';
import { useChat } from '@ai-sdk/react';
import { DefaultChatTransport } from 'ai';
import { Bot, Send, Sparkles, Square, X, AlertTriangle } from 'lucide-react';

const STARTER_PROMPTS = [
  'Inspect live BTCUSDT spread, microprice, and L1–L10 order book imbalance.',
  'Summarize Phase 2 TimescaleDB compression and EXPLAIN ANALYZE speedups.',
  'Compare current BTCUSDT and ETHUSDT top-of-book liquidity depth.',
];

export function CopilotDrawer({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  const [input, setInput] = useState('');
  const transport = useMemo(() => new DefaultChatTransport({ api: '/api/chat' }), []);
  const { messages, sendMessage, status, error, stop, clearError } = useChat({
    transport,
  });

  if (!open) return null;

  const busy = status === 'streaming' || status === 'submitted';

  function handleSend(text: string) {
    const trimmed = text.trim();
    if (!trimmed || busy) return;
    clearError();
    void sendMessage({ text: trimmed });
    setInput('');
  }

  return (
    <aside
      aria-label="LOBLab Quant Copilot"
      className="fixed inset-y-0 right-0 z-50 flex w-full max-w-md flex-col border-l border-white/10 bg-[#0a0f1a]/95 shadow-2xl backdrop-blur-xl"
    >
      <div className="flex items-center justify-between border-b border-white/10 px-4 py-3">
        <div className="flex items-center gap-2.5">
          <div className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/30 bg-cyan-500/10 text-cyan-300">
            <Bot className="h-4 w-4" />
          </div>
          <div>
            <p className="text-sm font-semibold text-white">LOBLab Quant Copilot</p>
            <p className="text-[11px] text-slate-400">
              Vercel AI Gateway · Live Tool Grounding
            </p>
          </div>
        </div>
        <button
          type="button"
          onClick={onClose}
          className="rounded-md p-1.5 text-slate-400 transition hover:bg-white/5 hover:text-white"
          aria-label="Close Copilot"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      <div className="flex-1 space-y-3 overflow-y-auto px-4 py-4">
        {messages.length === 0 && (
          <div className="space-y-3 rounded-xl border border-white/10 bg-white/[0.02] p-4">
            <div className="flex items-center gap-2 text-xs font-medium text-cyan-300">
              <Sparkles className="h-3.5 w-3.5" />
              <span>Grounded on live Binance L2 + Neon Postgres telemetry</span>
            </div>
            <p className="text-xs leading-relaxed text-slate-300">
              Ask about real-time spread, microprice skew, Phase 2 PostgreSQL benchmarks,
              or gap history. Unbuilt Phases 3–5 modules are reported transparently.
            </p>
            <div className="space-y-1.5 pt-1">
              {STARTER_PROMPTS.map((prompt) => (
                <button
                  key={prompt}
                  type="button"
                  onClick={() => handleSend(prompt)}
                  className="block w-full rounded-lg border border-white/10 bg-[#0d1422] px-3 py-2 text-left text-xs text-slate-200 transition hover:border-cyan-500/40 hover:bg-cyan-500/10"
                >
                  {prompt}
                </button>
              ))}
            </div>
          </div>
        )}

        {messages.map((message) => (
          <div
            key={message.id}
            className={`rounded-xl px-3.5 py-2.5 text-xs leading-relaxed ${
              message.role === 'user'
                ? 'ml-8 border border-cyan-500/25 bg-cyan-500/10 text-cyan-50'
                : 'mr-4 border border-white/10 bg-[#0e1525] text-slate-200'
            }`}
          >
            <div className="mb-1 font-mono text-[10px] uppercase tracking-wider text-slate-400">
              {message.role === 'user' ? 'Analyst' : 'Quant Copilot'}
            </div>
            <div className="space-y-1.5 whitespace-pre-wrap">
              {message.parts.map((part, idx) => {
                if (part.type === 'text') {
                  return <div key={`${message.id}-${idx}`}>{part.text}</div>;
                }
                if (part.type.startsWith('tool-')) {
                  return (
                    <div
                      key={`${message.id}-${idx}`}
                      className="rounded border border-emerald-500/20 bg-emerald-500/5 px-2 py-1 font-mono text-[10px] text-emerald-300"
                    >
                      tool call: {part.type.replace(/^tool-/, '')}
                    </div>
                  );
                }
                return null;
              })}
            </div>
          </div>
        ))}

        {error && (
          <div className="rounded-xl border border-amber-500/30 bg-amber-500/10 p-3 text-xs text-amber-200">
            <div className="flex items-start gap-2">
              <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-amber-400" />
              <div>
                <p className="font-medium">AI Gateway response interrupted</p>
                <p className="mt-1 text-[11px] text-amber-300/90">
                  {error.message || 'Check Vercel AI Gateway OIDC token or team credits.'}
                </p>
              </div>
            </div>
          </div>
        )}
      </div>

      <form
        onSubmit={(e) => {
          e.preventDefault();
          handleSend(input);
        }}
        className="border-t border-white/10 p-3"
      >
        <div className="flex items-center gap-2 rounded-xl border border-white/15 bg-[#06090f] px-3 py-2 focus-within:border-cyan-500/50">
          <input
            type="text"
            value={input}
            onChange={(e) => setInput(e.currentTarget.value)}
            placeholder="Ask about live book depth or DB metrics..."
            className="flex-1 bg-transparent text-xs text-white placeholder-slate-500 outline-none"
          />
          {busy ? (
            <button
              type="button"
              onClick={() => stop()}
              className="rounded-lg bg-rose-500/20 p-1.5 text-rose-300 hover:bg-rose-500/30"
              aria-label="Stop response"
            >
              <Square className="h-3.5 w-3.5" />
            </button>
          ) : (
            <button
              type="submit"
              disabled={!input.trim()}
              className="rounded-lg bg-cyan-500/20 p-1.5 text-cyan-300 transition hover:bg-cyan-500/30 disabled:opacity-40"
              aria-label="Send message"
            >
              <Send className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
      </form>
    </aside>
  );
}
