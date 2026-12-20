# Kyro Runtime Design

Status: design notes only. There is no `kyro-runtime` crate yet; the
interpreter uses the host's standard library.

## Goals

- Minimal mandatory runtime: a program that only does arithmetic and
  `print` should not link threads, a scheduler, or a GC.
- No garbage collector. Memory is managed by the language's ownership model
  (see `memory-model.md`), not by the runtime.
- Static linking preferred; dynamic interoperability retained for system
  libraries.
- The runtime is a set of small, separately linkable services, not a monolith.

## Services (planned, in order of introduction)

| Service | Needed by | Notes |
|---------|-----------|-------|
| Entry wrapper | every program | sets up `argc/argv`/environment, calls `main`, returns exit code |
| Panic / trap handler | overflow, bounds, explicit panics | message + optional location; profile decides unwind vs. abort |
| Formatted output | `print` | thin layer over the C runtime's stdout or direct OS writes |
| Allocator interface | heap values | default global allocator, overridable per-type/per-arena |
| Threads and atomics | concurrency (phase 11) | only linked when used |

## Compilation profiles and runtime contents

| Profile | Panic strategy | Debug info | Runtime included |
|---------|----------------|------------|------------------|
| `debug` | unwind + backtrace | full | print, panic with location, debug checks |
| `release` | unwind (default) | none | print, panic |
| `release-lto` | unwind | none | same as release, linked with LTO |
| `size` | abort | none | minimal print, panic without unwinding |
| `pgo` | unwind | none | same as release |

The table is a plan; only the interpreter exists today, so none of these
profiles are selectable yet.

## Panic semantics

A panic (today: integer overflow, division by zero, call-depth limit) ends the
program with a diagnostic on stderr and a non-zero exit code. Destructor
behaviour during panics will be specified with the memory model; until then
the only managed values are interpreter values and the process exits.

## Current reality

- `kyro run` links Rust's standard library through the interpreter.
- `print` writes to captured output, then the CLI writes it to stdout.
- No `kyro-runtime` symbols exist; there is nothing for a compiled program to
  link against yet.
