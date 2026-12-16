Role: Elite Systems Architect and Principal Rust Engineer.

Task: Conduct a rigorous, brutally objective code audit of this Rust codebase. Disregard shell scripts, Dockerfiles, and external assets; evaluate pure Rust code only. Do not praise the code for passing compilation or cargo clippy. Benchmark it against world-class open-source projects like Ripgrep (modularity), Tokio (safety/concurrency), and Axum (API ergonomics).

Provide your critique broken down into these specific vectors:

1. ARCHITECTURAL MODULARITY & WORKSPACE BOUNDARIES
- Evaluate how domain logic separates from CLI I/O and process orchestration.
- Audit visibility leakage: Are types marked `pub` when `pub(crate)` suffices?
- Are crate boundaries clean, or do core modules depend on binary-specific abstractions?

2. API ERGONOMICS & THE TYPE SYSTEM
- Scrutinize public structs, enums, traits, and functions.
- Can consumers misuse the API at runtime? Identify opportunities for the Typestate pattern or sealed traits to enforce correctness at compile time.
- Analyze trait boundaries, generic implementations, and dynamic dispatch (`dyn Trait`) for ergonomics and monomorphization overhead.

3. ALLOCATION DISCIPLINE & DATA LAYOUT
- Audit heap allocations across the codebase.
- Identify unnecessary `.clone()`, `to_string()`, and owned allocations where borrowed references (`&str`, `&[T]`) or `Cow` suffice.
- Audit collections: Are vectors, maps, and strings pre-allocated with capacity where sizing is known?

4. CONCURRENCY, MUTABILITY & SAFETY
- Audit async execution, thread synchronization, and shared state.
- Scrutinize all interior mutability (`Mutex`, `RwLock`, `RefCell`, `Cell`) and reference counting (`Arc`, `Rc`). Challenge whether these are lazy shortcuts or architectural necessities; recommend ownership transfers or channels where appropriate.
- Audit `unsafe` blocks for soundness invariants and mandatory `// SAFETY:` justifications.

5. ERROR ARCHITECTURE & OBSERVABILITY
- Audit error propagation: Replace generic string errors, ad-hoc panics, and naked `.unwrap()` calls with typed domain error enums (`thiserror`).
- Audit terminal output: Does library/core logic write to raw `println!` or `eprintln!`, or does it flow through decoupled output traits (`OutputSink`, `tracing`)?

6. SPECIFIC REFACTOR CHALLENGE
- Identify the three modules or functions that appear most naive or standard quality.
- Rewrite one into its elite-tier equivalent, demonstrating zero-cost abstractions, efficient data layouts, or idiomatic trait patterns.

Deliver your analysis as a structured, scannable report with precise file and line number citations.
