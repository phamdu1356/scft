# SCFT

Desktop companion prototype for connecting smartphones (target: Android) with PCs over LAN/Tailscale to transfer files with SHA-256 verification and run two-way device utilities.

## Current Stage

`scft` (`0.1.0`) is an **early desktop prototype** written in Java 21 and JavaFX 21.

- **Implemented in desktop app**: pairing over TCP (`SCFT1`, default port `45454`), chunked file transfer (`256 KB` frames) with SHA-256 verification, legacy `T_FILE` receive compatibility, automatic reconnect on unexpected drops, and 10 two-way utilities in the **Tiện ích** tab (RTT ping & battery/network status, clipboard sync, quick chat, find device, open URL, remote screenshot with confirmation, media controls, desktop notifications, multi-file queue, searchable activity history).
- **Simulated / incomplete**: the **Màn hình** tab is explicitly a simulation (`MÔ PHỎNG`); several `SystemOps` features (media controls, desktop notifications, battery reporting) currently target Linux only; the Android companion app is not in this repository yet.

## Tech Stack

- **Language & Build**: Java 21 (`maven.compiler.release=21`), Maven (`pom.xml`)
- **UI**: JavaFX `21.0.5` (`javafx-controls`), AtlantaFX `2.0.1` (`PrimerLight` / `PrimerDark`), Ikonli `12.3.1` (`ikonli-feather-pack`)
- **Tests**: Standalone self-test harness at [LinkServiceSelfTest.java](src/test/java/scft/LinkServiceSelfTest.java)

## Running & Testing

```bash
# Compile
mvn -q compile

# Run GUI
mvn javafx:run
```

For two-instance local testing and protocol self-test commands, see [DEMO.md](DEMO.md).

## Project Documentation

- [PLAN.md](PLAN.md) — Roadmap, planned utilities, optimization targets, and Flip3 demo constraints
- [CRITIQUE.md](CRITIQUE.md) — UI/UX review (38 items) and fix tracking
- [DEMO.md](DEMO.md) — Two-instance demo guide, Linux test results, and known limitations

## Local AI Agent Configuration

Local AI agent instructions, rules, skills, workflows, task tracking, and session context (`.agents/`, `AGENTS.md`, `GEMINI.md`, `.claude/`) are intentionally excluded from version control via `.gitignore`. Developers using Antigravity or other AI coding agents maintain their local agent environment outside Git commits.
