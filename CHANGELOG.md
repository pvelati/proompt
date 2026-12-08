# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - unreleased

### Added

- `generate` and `optimize` commands for natural, system, user, project, and goal instructions, with
  artifacts `PROMPT.txt`, `SYSTEM.md`, `USER.md`, `PROJECT.md`, `GOAL.md`, and `CONTEXT.md`.
- Built-in Qwen4-35B-A3B target profile with capability provenance (`verified`, `configured`, `unknown`).
- OpenAI-compatible provider (non-streaming chat completions, model listing) with a loopback-only default
  policy.
- Primary-prompt character limit (default 499) with a correction loop and explicit failure.
- Optimization controls: reasoning, verbosity, depth, objective, and strategy (`single`, `refine`).
- Token management: input, output, and total budgets plus an iteration limit, with reported or estimated
  labelling.
- `validate`, `models [--check]`, and `config show|path|init` commands.
- Text, Markdown, and versioned JSON output (schema `"1"`) with stable exit codes.
- TOML configuration with XDG paths and precedence CLI > env > file > defaults.
- Nix flake (package, checks, dev shell), `shell.nix`, and GitHub Actions CI.
- Native CI builds and tests for Linux (x86_64, aarch64), macOS (aarch64), and Windows (x86_64, aarch64).
- Windows configuration fallback to `%APPDATA%\proompt\config.toml`.
