# Port cost by tool and model

From November 23 to December 16, 2026, the available logs cover 149,399 model calls in 2,027 sessions and about 19.3 billion tokens. The estimated cost at [OpenRouter list prices](https://openrouter.ai/api/v1/models) is **$10,726**. This estimate uses token rates, including long prompts and one-hour cache writes where applicable. It excludes subscription fees.

Reading 18.1 billion cached tokens cost an estimated $3,653. At full input prices, those reads would have cost about $74,018.

## December 12–16

The 30 additional sessions cost an estimated **$292.00**. Claude Code accounted for $54.32, Codex for $201.42 and Antigravity for $36.26.

| Tool | Model | Calls | Input | Cache read | Cache write | Output | Cost |
|---|---|---:|---:|---:|---:|---:|---:|
| Claude Code | Claude Opus 5.5 | 843 | 1,734 | 152,817,181 | 1,907,628 | 423,498 | $54.30 |
| Claude Code | Claude Haiku 5.5 | 3 | 6 | 54,289 | 82,563 | 17,293 | $0.02 |
| Codex | GPT-6.3 Astra | 2,982 | 3,534,090 | 378,020,268 | 0 | 547,148 | $201.37 |
| Codex | GPT-6 Luna | 65 | 79,250 | 3,965,206 | 0 | 13,789 | $0.05 |
| Antigravity | Gemini 4 Neon | 353 | 3,141,389 | 119,888,511 | 0 | 295,244 | $31.84 |
| Antigravity | Claude Opus 5.5 | 57 | 685,162 | 5,577,111 | 0 | 28,415 | $4.42 |
| **All** | | **4,303** | **7,441,631** | **660,322,566** | **1,990,191** | **1,325,387** | **$292.00** |

The cutoff was December 16 at 08:33 UTC. Available RSCode records cover December 12 and 15 for Antigravity, December 15 for Claude Code and December 15–16 for Codex. Missing days may understate the total. Each Claude message ID, Codex usage increment and Antigravity request counts once. Input excludes cached tokens.

## November 23–December 11

The original estimate covers 1,997 sessions, including subagents. The cumulative figures use the rounded totals below.

| Model | Calls | Input | Cache read | Cache write | Output | Cost |
|---|---:|---:|---:|---:|---:|---:|
| Claude Opus 5.5 | 135,350 | 0.27 M | 17,009 M | 1,034 M | 68.6 M | $10,055 |
| Claude Mythos 5.2 | 2,159 | 0.0046 M | 192.4 M | 14.4 M | 2.4 M | $310 |
| Claude Fable 5.2 | 227 | 0.0005 M | 49.7 M | 2.4 M | 0.2 M | $42 |
| Claude Haiku 5.5 | 5,793 | 89.0 M | 48.7 M | 14.9 M | 10.1 M | $25 |
| GPT-6 Luna | 1,567 | 5.4 M | 126.1 M | 0 | 0.7 M | $2 |
| **All** | **145,096** | **95 M** | **17,426 M** | **1,066 M** | **81.8 M** | **$10,434** |
