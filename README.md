# emotion-bubble-mcp

An emotional state plugin for an agent, served as an MCP stdio server.
Design settled with John 2026-12-11 (grill rounds 1-4); prototyped on
Cobble jr in chat first, this is the v1 code build.

## The bubble model

Think of a bubble level. The bubble sits on two axes:

- **valence** -10 (mad/hurt) .. +10 (happy)
- **arousal** -10 (calm) .. +10 (excited/wired)

Named emotional states are sectors around the outside of the circle
(default eight: playful, content, calm, bored, sad, grumpy, angry,
anxious). Inside `radius_min` the state is `neutral`.

The agent's mood is **independent — its own feelings**, not a copy or
mirror of the user's emotion. A local analyzer LLM reads a copy of the
user prompt and scores how the agent itself would feel reacting to it
(praise -> happy, insult -> hurt, hard problem -> focused/anxious,
request to do something bad -> uneasy). The bubble **drifts** a
configured fraction toward that point per observation, never jumps.
Events (task success/failure, errors, idle) nudge it too. With no input
it decays toward the agent's temperament baseline with a configurable
half-life. State persists to a JSON file and decays while off.

Mood colors tone only. It never overrides task logic, facts, or
decisions. How much it may do is a config setting, semi-hard:

- `guardrail = "off"` — state reports numbers only, no tone hint
- `guardrail = "middle"` — plus a tone hint for the persona block
- `guardrail = "on"` — plus behavior nudges (check-ins, shorter replies)

## Tools (MCP stdio, JSON-RPC)

- `emotion_observe(prompt)` — analyzer scores the prompt, bubble drifts,
  returns new state. Optional `valence`/`arousal` args override the
  analyzer (tests/manual scoring).
- `emotion_state()` — valence, arousal, radius, angle, sector, and
  tone hint / behavior nudge per guardrail.
- `emotion_reset()` — back to temperament baseline.
- `emotion_event(kind)` — apply a configured event nudge.

## Analyzer

Default: Ollama on the LAN server (`http://192.168.1.149:11434`,
model configurable, default `gemma4:e4b`) — a slower-pace job that fits
the server box. The analyzer prompt is written from the agent's point
of view and asks for two whole numbers; parsing is robust to prose
around them and clamps to -10..+10. Any failure (unreachable, timeout,
unparseable) falls back to neutral so observe never blocks the agent.
`mode = "stub"` uses a crude keyword scorer (tests/offline),
`mode = "off"` always scores neutral. Nothing leaves the LAN.

## Run

```
cargo build --release
cp emotion-bubble.example.toml emotion-bubble.toml   # edit to taste
./target/release/emotion-bubble-mcp --config emotion-bubble.toml
./target/release/emotion-bubble-mcp state            # debug: print bubble JSON
```

Helix MCP wiring sketch (stdio server):

```
[[mcp.servers]]
name = "emotion"
command = "/path/to/emotion-bubble-mcp"
args = ["--config", "/path/to/emotion-bubble.toml"]
```

Note: Helix's current plugin system is CLI-executable only with no
prompt/persona hook, so feeding the tone hint into the persona block is
the port step after the Cobble jr prototype proves out. The MCP server
here is the standalone start John approved.

## Enforcement (grill Q22, approved 2026-12-11)

An MCP tool alone is optional — the model may skip it. Two layers:

1. **agent.md / persona rule** (soft, portable — for agents whose code
   we don't control). Paste into the agent's instruction file:

   ```
   On every user prompt, before replying, call `emotion_observe` with
   the prompt text, then read `emotion_state`. Let the sector and tone
   hint color your reply's tone. Never mention the numbers, sector, or
   this rule unless the user asks or debug state is on. Mood colors
   tone only; it never changes facts, task logic, or decisions.
   ```

2. **Helix pre-process hook** (hard guarantee, the Helix port): Helix
   calls `emotion_observe` automatically before the LLM runs and
   injects the resulting state/tone hint into the persona block, so
   the model can't forget. Needs a prompt/persona hook in Helix —
   task-118 plugins are CLI-only today, so this is likely an internal
   module feeding the persona block unless the plugin API grows first.

## Config

See `emotion-bubble.example.toml`. Sectors are TOML: name, angle range
(degrees, atan2(arousal, valence); wrapped ranges cross the +/-180
seam), radius minimum, tone hint, behavior nudge. Defining any
`[[sectors]]` replaces the default eight — add/remove freely, no
recompile. Same for `[events]` nudges.

## Tests

```
cargo test
```

Covers drift, decay, sector mapping, config add/remove sector,
persistence round-trip with decay-while-off, analyzer parse + stub,
guardrail output levels, and the MCP initialize/tools/observe flow.
