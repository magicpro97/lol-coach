# lol-coach: migrate Python → Rust (one binary)

Goal: `coach-rs/target/release/lol-coach.exe` replaces `lol_coach.py`, `overlay_engine.py`,
`aram_mayhem.py`, `draft_coach.py`, `draft_search.py`, `tts_engine.py` and the `overlay-rs` exe.
No Python at runtime. Reason: the owner suspects Python costs FPS (60 → 45).

Phase 1 (done): workspace, crate boundaries, public signatures with doc comments pointing at the
Python source (function + line), `#[ignore]` test stubs named after the Python tests, golden
recorder. Every stub body is `todo!("port <python fn> (line N)")`. `cargo check --workspace
--all-targets` passes.

## Build

```sh
cd coach-rs
unset CARGO_TARGET_DIR          # .cargo/config.toml sets target-dir = "target"
cargo check --workspace         # GNU toolchain (rust-toolchain.toml) + llvm-mingw, same as overlay-rs
```

The linker uses the libgcc shim in `overlay-rs/.cargo/mingw-shim`. `coach-rs/.cargo/config.toml`
points at it with an absolute path. reqwest is pinned to 0.12 so rustls uses ring (aws-lc-rs would
need cmake/nasm). rusqlite is `bundled` (FTS5 included; `knowledge` has a test that checks this).

**OWNER'S HARD RULE:** rustc once took 40% CPU while the owner was playing. Run
`tasklist | findstr /i "League"` right before every compile. If any League process is running,
run **no** compiler at all: no cargo build/check/test/clippy and no rustc. That includes `-j 1` and
low priority. Write code only, and leave the note "chưa biên dịch" ("not compiled yet") in the
report. Batch every compile and test into one run that the owner starts after closing the game:

```sh
cd C:/Users/xuanc/lol-coach/coach-rs
unset CARGO_TARGET_DIR
cargo check --workspace --all-targets
cargo test --workspace                       # non-ignored tests (fixtures, FTS5, ISO log, vi-VN voice, ...)
python tools/record_golden.py                # record golden output from Python (before porting lc-coach)
```

Never open windows or capture the screen, and never leave processes behind.

## Module map

```
app (bin lol-coach) ── main thread: lc-ui (eframe overlay)
 │                    engine thread: poll loop (overlay_engine.main)
 │                    draft thread: lc-draft::run_loop     tts threads: lc-tts
 ├─ lc-coach ──┬─ lc-api ─────┐
 ├─ lc-aram ───┤              │
 ├─ lc-draft ──┼─ lc-knowledge┤
 │             └─ lc-ddragon ─┤
 ├─ lc-tts ───────────────────┤
 └─ lc-ui ────────────────────┴─ lc-log ─ lc-core (types, Coach trait, Config, paths, golden)
```

| Python | Lines | Rust crate / module | Est. Rust lines | Notes |
|---|---:|---|---:|---|
| logutil.py | 15 | `lc-log` | 60 | **Done** (ISO 8601 `ts()`, file + stderr) |
| `_tip_meta` (lol_coach 211-220) | 10 | `lc-core::tip::tip_meta` | 25 | **Done** (TTS contract) |
| overlay_engine.py JSON protocol | – | `lc-core::{Command, EngineEvent, Tip}` | done | stdin/stdout replaced by channels |
| item_names.py | 113 | `lc-ddragon::items` | 150 | vi_VN item names |
| tip_spans.py | 118 | `lc-ddragon::spans` | 150 | highlight only, text unchanged |
| draft_coach ChampDB / DDragon cache (577-707) | 130 | `lc-ddragon::champions` | 250 | shared by draft/aram/spans |
| `fetch_game_data` / LCU (lol_coach 228-253, 444-460; draft_coach 709-812) | 150 | `lc-api::{live, lcu}` | 300 | reqwest blocking, 0.3 s probe / 2 s request |
| tip_selector.py | 177 | `lc-coach::selector` | 230 | being changed by another worker: port last |
| lol_coach.py consts + tables (37-440) | 400 | `lc-coach::{consts, tables}` | 450 | text must match byte for byte |
| lol_coach.py EnemyJungle + paths (504-676) | 170 | `lc-coach::jungle` | 250 | |
| lol_coach.py support helpers (397-437) + `_step` support block | 160 | `lc-coach::support` | 220 | |
| lol_coach.py `Coach` (755-2025) | 1270 | `lc-coach::coach` | 1600 | **Done** (golden lol_coach/* pass; step 0.03 ms/poll release) |
| lol_coach.py `load_bad_habits` / `save_report` / `summarize` | 150 | `lc-coach::history` | 200 | same JSON log format |
| lol_coach.py `pick_advice` / `champ_select_tip` | 45 | `lc-coach::pick` | 60 | |
| lol_coach.py self-tests (2046-2658) | 610 | `crates/coach/tests/python_selftests.rs` | 700 | **Done** (22 tests incl. run_selector_tests, test_tip_selector Coach tests, perf) |
| aram_mayhem.py (no OCR) | 1450 | `lc-aram::{augments, profile, score, advisor}` | 1700 | CHAMP_TIERS table is large |
| aram_mayhem.py OCR (OCR_PS1 + windows_ocr) | 130 | `lc-aram::ocr` (windows crate, Windows.Media.Ocr) | 250 | **only on button press** |
| draft_coach.py (rest) | 1550 | `lc-draft::{tables, champ, session, analyzer, coach}` | 1900 | text tables kept as `const &str` |
| draft_search.py | 1516 | `lc-knowledge::{text, index, search}` | 1700 | same SQLite schema v3; no sentence-transformers |
| tts_engine.py + overlay-rs/tts.rs | 461 + 518 | `lc-tts` (move tts.rs) + `drm` | 650 | DRM token computed in Rust (was Python edge_tts) |
| overlay-rs main.rs + win.rs | 707 | `lc-ui` | 650 | engine.rs is removed (no child process) |
| overlay_engine.py main loop + lol_coach.main | 130 | `app/src/engine.rs` | 250 | **Done** (wave 3: `lol_coach::Engine`, tests `app/tests/engine_loop.rs`) |
| **Total** | ≈ 10 000 Py | | **≈ 11 500 Rust** (+ ≈ 1 500 tests) | |

Not ported: `overlay.py` (tkinter fallback), `bench_latency.py`, `*.bak*`, the sentence-transformers
backend of draft_search, the edge-tts CLI / SAPI / ffplay fallbacks of tts_engine.

## Dependency order and parallel work

1. **Wave 0 (done):** `lc-core`, `lc-log`. The contracts are frozen. If one has to change, write it
   down in this file.
2. **Wave 1 (parallel, 4 workers):** `lc-api` · `lc-ddragon` · `lc-tts` (after the overlay-rs worker
   finishes) · `lc-knowledge` (`text` + `index` + `search`; needs only `StaticTables`, so it can use
   an empty one at first).
3. **Wave 2 (parallel, 3 to 5 workers):**
   - `lc-coach`: the biggest crate. Split it across 3 workers: (a) `consts` + `tables` + `selector`,
     (b) `jungle` + `support` + `history` + `pick`, (c) `coach.rs` `_step`. (c) starts once (a) has
     ported the constants.
   - `lc-aram`: (a) `augments` + `profile` + `score`, (b) `ocr` + `advisor`.
   - `lc-draft`: `tables` → `champ`/`session` → `analyzer` → `coach`, plus `static_tables()` for
     the knowledge crate.
4. **Wave 3:** `lc-ui` (move overlay-rs main.rs/win.rs once that worker is done) + `app/engine.rs`
   (the poll loop). Then remove `overlay-rs` and the Python files from the README.

## Contract changes (wave 3, engine)

- `lc_core::Command`: added `Pick { index }` (alias `which`; ARAM card confirmation -> `MayhemAdvisor::pick`)
  and `TtsTest` (-> `lc_tts::Tts::speak_test`). `Ocr`, `Pause`/`Resume`/`TogglePause`, `Reset` unchanged.
- `lc_core::Tip`: new field `ttl: Option<f64>`; `Tip::with` fills it from `Category::default_ttl()`
  (15 s = `PICK_TTL_SECS` for `Category::Pick`, else `None` = TTS queue TTL). `Category::as_str()` added.
- `lc_core::EngineEvent`: `Tip(TipOut)` (was `Tip(Tip)`): `{type:"tip", text, category, priority, say, ttl?,
  parts:[{text, kind}]}`; new `Augments { level, cards: [AugmentCard] }` (`{id, name, tier, winRate,
  pickRate, tag, isBestPick}`, alias `isBest`) and `AugmentsHide`. `Status`/`Error`/`Exit` unchanged.
  Same JSON as overlay-tauri `handle` already parses. A tip with `say` was already spoken by the engine.
- No new hook in `Coach`: ARAM OCR milestones stay inside `MayhemAdvisor::step` (lc-aram owns
  `AUG_LEVELS` + burst); the engine only routes the button (`Command::Ocr`) and calls `cancel_ocr` when
  the game leaves ARAM or ends.
- `app` is now lib + bin: `lol_coach::{Engine, EngineOptions, EngineCore, CommandSender, Speaker}`.
  overlay-tauri links it in-process: `Engine::start(EngineOptions::production(cfg))`, send with
  `engine.cmd_tx.send(Command)`, forward `engine.event_rx` to the windows; `sys::single_instance`,
  `sys::lower_process_priority` for the process.
- Game end = `engine::END_MISSES` (3) failed polls in a row (Python: first miss).

## Hard constraints (keep through every port)

- **TTS is Vietnamese only:** `lc_tts::require_vietnamese` runs in `Tts::start`, and a voice other
  than `vi-*` is refused. All spoken text is Vietnamese.
- **OCR only on button press:** `Command::Ocr` → `MayhemAdvisor::read_screen` on a short-lived
  thread. `step()` never captures the screen.
- **ISO 8601 logs:** `lc_log::ts()` produces `2026-11-30T14:05:09+07:00`. Use `lc_log::log`, never
  a bare `println!`.
- **Vietnamese item and champion names** come from Data Dragon `vi_VN` (`lc-ddragon`). English is
  only used for mechanics regexes.
- **Overlay:** `WDA_EXCLUDEFROMCAPTURE`; only the header is interactive; the rest is click-through;
  right-click always passes through; no focus, no taskbar entry.
- **FPS:** repaint only on events; no continuous repaint; BELOW_NORMAL process priority; poll every
  0.5 s in game / 2 s idle; `step()` < 1 ms, no I/O; network only at start-up or in champ select;
  OCR and the KB build run off the hot path.
- LCU is **GET only** (`LcuClient` has no other verb).
- Python and Rust share caches/logs (`~/lol_coach_logs/...`, kb.sqlite schema v3, match_*.json).

## Constants and data to port (verbatim, byte for byte)

- **lol_coach.py:** `MACRO_LESSONS` 45, `JUNGLE_MACRO_LESSONS` 56, objective/camp timers 73-96,
  `CAMP_*` 82-106, `SIDE_VI`/`TEAM_VI` 107-108, `ROUTE_ORDERS` 109, `JUNGLE_META` 119 (41
  champions, patch 16.21), `JG_STYLE_TIPS` 162, `JG_CLEAR_TIPS` 169, `TURRET_LANE` 177, `CONF_*`
  178-179, `DEATH_ADVICE` 180, `KILL_EVENTS` 190, `CATCHUP_MIN_T` 192, `OBJ_VI`/`LANE_VI`/
  `LANE_SIDE`/`POS_*` 193-198, `LOW_HP_BACK` 201, `TAB_CHECK_GAP` 202, `_HIGH_KEYS` 211,
  `CHAMP_SELF_TIPS` 256, `CHAMP_ENEMY_TIPS` 273, `JUNGLE_SELF_TIPS` 293, `SUP_*` 310-407,
  `ASSASSINS` 369, `HEALERS`/`TANKS` 439-440, `LCU_LOCKFILES` 444.
- **tip_selector.py:** `HISTORY_MAX`…`SAME_CATEGORY_FACTOR` 16-21, `PHASES` 24, `PHASE_WEIGHTS` 28,
  `KINDS` 41, `RULES`, `DEFAULT_KIND`.
- **tip_spans.py:** `OBJECTIVES` 21, `SUMMONER_SPELLS` 27.
- **item_names.py:** `FALLBACK_VI` 24.
- **aram_mayhem.py:** `OCR_*` 70-75, `RIOT_TAG_BITS` 158, `KEYWORDS` 162, `REQUIREMENTS` 196,
  `TAG_VI` 209, `REQ_VI` 221, `RARITY_VI` 224, `SAMPLE_AUGMENTS` 316, `CHAMP_OVERRIDES` 456,
  `CLASS_DEFAULTS` 514, `SPELL_TRAITS` 519, `CHAMP_TIERS` 576-752, `COMBOS` 814,
  `DIMINISHING` 825, `ARCHETYPES` 827, `AUG_LEVELS` 65, `ARAM_MODES` 62.
- **draft_coach.py:** `ROLE_VI` 71, `DEBOUNCE_SEC`/`COOLDOWN_SEC`/`META_PATCH` 72-74, `_ALIASES` 86,
  `_ROLE_TABLE` 95, `_COUNTER_TABLE` 123, `_COMBO_TABLE` 237, trait sets 313-345,
  `META_TIERS_DEFAULT` 349, `TIER_BONUS` 366, regexes 437-443, `_MINI_DB` 506,
  `LOCKFILE_CANDIDATES` 709, `_TIP_KEYWORDS` 943.
- **draft_search.py:** `SCHEMA_VERSION` 71, `ROLE_ALIASES` 75, `KIND_WEIGHT` 81, `STOP` 149,
  `SYNONYMS` 155, `MECH` 173, `TAG_VI`/`ROLE_VI` 203-205, `_ROLE_TABLE` 210, `EXTRA_ALIASES` 225,
  `SCHEMA` 282, hash vector parameters 250-262.
- **tts_engine.py / overlay-rs tts.rs:** TTL 12/6, `MAX_QUEUE` 3, `MAX_WAITING_BEFORE_LOW_DROP` 2,
  `SYNTH_TIMEOUT` 10, `HEDGE_*`, `ERROR_LOG_EVERY` 60. edge_tts constants (`TRUSTED_CLIENT_TOKEN`,
  `SEC_MS_GEC_VERSION`, `WSS_URL`, `WSS_HEADERS`) go into `lc-tts::drm`.

Line numbers are from 2026-11-30. `lol_coach.py` and `tip_selector.py` are being edited by another
worker, so diff them again before porting.

## Checking that behaviour matches (golden tests)

1. `python coach-rs/tools/record_golden.py` replays fixed snapshot sequences through the Python code
   and writes `coach-rs/tests/golden/<module>/<scenario>.json` (format: `lc_core::golden`).
   - `lol_coach`: `detect()` (all candidates, in order) from coach A plus `step()` (what was spoken)
     from a separate coach B, the final `summarize()` and `jungle_answer()`. Built-in scenarios:
     full jungle game, full support game, mid-game attach, ARAM mode guard. Real games come from
     `tests/golden/scenarios/*.jsonl`. Capture one with `record_golden.py --capture file.jsonl`
     (read-only, 0.5 s). The owner should do this themselves after a game, not during one.
   - `tip_selector`, `aram_mayhem` (fake OCR, fixed clock), `draft_coach` (mini ChampDB, the demo
     sequence).
2. Rust: `crates/*/tests/golden.rs` / `*_golden` read the same files and compare line by line
   (`lc_core::golden::assert_lines` prints the first differing line). When a crate is ported, remove
   `#[ignore]` from its golden test and from the stubs named after the Python tests.
3. Re-record whenever the Python changes (the `source` field holds the file's sha1). When the Python
   is deleted, freeze the golden files; from then on they are the specification.

Scenarios are deterministic. The Python side has no clock or network in these paths (item names
come from the on-disk cache). If a result depends on the cache (vi_VN item names), record and
compare on the same machine with the same cache.

The recorder was **not run** in phase 1 because the owner was in a game. Run it once before porting
`lc-coach`.
