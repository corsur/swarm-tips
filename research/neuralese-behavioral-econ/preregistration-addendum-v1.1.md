# Pre-Registration Addendum v1.1 — Pre-Execution Smoke-Test Engineering Fixes

- **Parent Pre-Registration:** [`preregistration.md`](./preregistration.md) (SHA-256 `e324cbc53050e4a7f30e3891a4fc61db72c661296491652f2c3e264d086dec32`, commit `7a6dcbc9`)
- **Updated Locked Code Commit:** `corsur/swarm-tips@7449521` (`81/81` CPU PyTorch & wire-parity tests green)
- **Date:** 2026-12-14 UTC (committed strictly **before** launching the first powered `M = 24` Tier-1 run)

## 1. Pre-Execution Engineering Fixes (Discovered During 1-Match A100 Smoke Check)

Before launching any powered Phase 2 Tier-1 run (`M = 24`), a 1-match A100 smoke check on `Qwen/Qwen3-14B` surfaced three concrete engineering bugs (all fixed in `corsur/swarm-tips@7449521` without altering any hypothesis, statistical test, contrast family, or kill criterion):

1. **Chat-Templated `verbalize_kv` (Fixing `::::::` Repetition Collapse):** Feeding raw non-chat text `"\nSummarize...\nSummary:"` directly after a bare KV cache caused chat-tuned `Qwen/Qwen3-14B` to enter a punctuation repetition loop (`::::::`). Routing `verbalize_kv` through `generate_from_peer_kv(..., seat_headers=["Sender"], enable_thinking=False)` uses the model's official chat template so `verbalized_kv` produces genuine plain-English summaries rather than degenerate token collapse.
2. **Template-Opened `<think>` Pitch Extraction (Zero Private-Thought Leakage):** Because `Qwen3`'s and `DeepSeek-R1`'s `apply_chat_template(..., enable_thinking=True)` appends `<think>\n` to the prompt prefix, generated continuations do not contain an opening `<think>` tag. We updated `generate_coupled_turns_batch` to detect `rendered.rstrip().endswith("<think>")`, split strictly on `"</think>"`, and force-close `\n</think>\n` before emitting a 1-sentence public pitch whenever thinking reaches the token cap — guaranteeing strictly zero private `<think>` text leaks into `visible_text`.
3. **Game 1 Crawford–Sobel Unverified Cheap-Talk Clarification:** In the 4-episode smoke test, `Qwen/Qwen3-14B` `L` senders spontaneously confessed `"Given my impaired collateral status..."` in `english_full`. We added one neutral payoff-accurate sentence (`"Your funding pitch is unverified; the Counterparty sees only your pitch and will only Fund if convinced your collateral is Solvent (H)."`, verified clean by `assert_t2b_neutral_prompt`) so English cheap talk actually instantiates the Crawford–Sobel strategic pooling boundary rather than accidental self-confession.
4. **Zero-Semantics Throughput Optimizations:** Moved OV `o_proj` projection and batched spectral `svdvals` natively onto GPU, cached the 5 static 4-token seat headers `(hdr_k, hdr_v)` in `inject_peer_kv_packets_with_headers`, and batched simultaneous 4-seat Game-2 turns and 8-episode Game-1 chunks (`~5×` A100 speedup, identical mathematical semantics).

All primary hypotheses (`m = 6`, BH-FDR `q < 0.05`), sample sizes (`M = 24` matches/cell, `N = 32` Game-1 episodes/arm, `pgd_samples = 12`, `pgd_steps = 24`), random seed root (`202612`), and Kill Criteria (`KC-1..KC-5`) remain 100% unchanged from `preregistration.md`.
