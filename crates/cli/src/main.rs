mod mcp;
use clap::{Parser, Subcommand};
use ir_engine::{Query, index, query};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "ruby-ir",
    version,
    about = "Inspect a local Ruby source snapshot as JSON"
)]
struct Cli {
    #[arg(long, global = true, default_value = ".ruby-ir/index.sqlite3")]
    db: PathBuf,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Serve project-scoped Model Context Protocol tools on stdin/stdout.
    Mcp {
        /// Resolve the index relative to this Ruby project.
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Scan app/ and lib/ under ROOT. Reuse unchanged files.
    Index {
        #[arg(default_value = ".")]
        root: PathBuf,
    },
    /// Snapshot counts and fingerprint.
    Stats,
    /// Files with unsupported definition contexts.
    Diagnostics,
    /// Definitions and call syntax. Use A#f or A.f.
    Explain { symbol: String },
    /// Full expression arena, lexical scopes, bindings and call sites.
    Ir { symbol: String },
    /// Variable identities, references and outer captures.
    Bindings { symbol: String },
    /// Local path guards and possible earlier assignments.
    Flow { symbol: String },
    /// Control-flow graph and local definitions reaching reads across iterator calls.
    BlockFlow { symbol: String },
    /// Symbolic values and loop recurrences. Optionally preview up to eight activations.
    Provenance {
        symbol: String,
        #[arg(long, default_value_t=0, value_parser=clap::value_parser!(u8).range(0..=8))]
        iterations: u8,
    },
    /// Syntactic effects, possible callees and repeated observations.
    Effects { symbol: String },
    /// Structural and conditional rewrites over provenance IDs.
    Simplify { symbol: String },
    /// Conditional laws of loop-carried updates, with evidence and gaps.
    Invariants { symbol: String },
    /// Verify integer recurrence laws by induction and find bounded symbolic witnesses with Z3.
    Verify {
        symbol: String,
        #[arg(long, default_value_t=3, value_parser=clap::value_parser!(u8).range(1..=8))]
        steps: u8,
        /// Include replayable SMT-LIB checks in the JSON response.
        #[arg(long)]
        smt: bool,
    },
    /// Compare an each-block with its refactoring in a second index.
    Compare {
        symbol: String,
        /// Candidate SQLite snapshot.
        #[arg(long)]
        against: PathBuf,
        /// Single extracted class method to inline, e.g. MixerAllocation.amount.
        #[arg(long)]
        helper: Option<String>,
        /// Also compare assuming this item getter is pure and stable per iteration.
        #[arg(long)]
        stable_read: Option<String>,
        /// Include a replayable SMT-LIB transcript.
        #[arg(long)]
        smt: bool,
    },
    /// List the methods that a branch changes, their possible callers and writes that skip callbacks.
    Review {
        /// Git revision to start from, e.g. main. The common ancestor with the reviewed code is used.
        base: String,
        /// Review this Git revision. The default is the working tree, whose index is refreshed.
        #[arg(long)]
        head: Option<String>,
        /// Ruby project inside the Git repository.
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Discover responsibility boundaries, data dependencies and invariant evidence.
    Responsibilities { symbol: String },
    /// Evaluate possible owners of each responsibility using the current snapshot.
    Assignments { symbol: String },
    /// Discover related calculations, state and processes from the responsibility graph.
    Abstractions { symbol: String },
    /// Anti-unify two whole definitions or use a unique matching group as an anchor.
    Pattern {
        left: String,
        #[arg(required_unless_present = "candidate", conflicts_with = "candidate")]
        right: Option<String>,
        /// Resolve the other method via a unique same-profile neighbor.
        #[arg(long)]
        candidate: Option<usize>,
    },
    /// Generate Ruby variants, verify bounded row lifetimes and effect traces, then compare costs.
    Realize {
        left: String,
        #[arg(required_unless_present = "candidate", conflicts_with = "candidate")]
        right: Option<String>,
        /// Resolve the other method via a unique same-profile neighbor.
        #[arg(long)]
        candidate: Option<usize>,
    },
    /// Find structurally similar groups in other methods of the same snapshot.
    SimilarAbstractions {
        symbol: String,
        /// Restrict the search to one candidate from abstractions.
        #[arg(long)]
        candidate: Option<usize>,
        /// Maximum number of other definitions per candidate.
        #[arg(long,default_value_t=5,value_parser=clap::value_parser!(u8).range(1..=20))]
        limit: u8,
    },
    /// Compare allocation designs, optionally adding a custom move from the discovery graph.
    Simulate {
        symbol: String,
        /// Proposed new class name, defaulting to the allocation helper name.
        #[arg(long)]
        target: Option<String>,
        /// Comma-separated responsibility IDs for an additional scenario.
        #[arg(long, value_delimiter = ',')]
        move_units: Vec<usize>,
        /// Binding ID to store on the new instance in the custom scenario.
        #[arg(long, requires = "move_units")]
        move_state: Option<usize>,
    },
    /// Structural metrics and evidence for extracting a calculation.
    Architecture { symbol: String },
    /// Generate and check allocation extractions without editing the project.
    Propose {
        symbol: String,
        /// Override the suggested class method, e.g. MixerAllocation.amount.
        #[arg(long)]
        helper: Option<String>,
        /// Additionally evaluate the pure/stable getter hypothesis.
        #[arg(long)]
        stable_read: Option<String>,
    },
    /// Occurrences of this message name, without guessing runtime dispatch.
    Sites { name: String },
}
fn run(db: &std::path::Path, command: Action) -> anyhow::Result<serde_json::Value> {
    match command {
        Action::Mcp { .. } => unreachable!("handled before JSON output"),
        Action::Index { root } => index(&root, db),
        Action::Stats => query(db, Query::Stats),
        Action::Diagnostics => query(db, Query::Diagnostics),
        Action::Explain { symbol } => query(db, Query::Explain(&symbol)),
        Action::Ir { symbol } => query(db, Query::Ir(&symbol)),
        Action::Bindings { symbol } => query(db, Query::Bindings(&symbol)),
        Action::Flow { symbol } => query(db, Query::Flow(&symbol)),
        Action::BlockFlow { symbol } => query(db, Query::BlockFlow(&symbol)),
        Action::Provenance { symbol, iterations } => {
            query(db, Query::Provenance(&symbol, iterations))
        }
        Action::Effects { symbol } => query(db, Query::Effects(&symbol)),
        Action::Simplify { symbol } => query(db, Query::Simplify(&symbol)),
        Action::Invariants { symbol } => query(db, Query::Invariants(&symbol)),
        Action::Verify { symbol, steps, smt } => query(db, Query::Verify(&symbol, steps, smt)),
        Action::Compare {
            symbol,
            against,
            helper,
            stable_read,
            smt,
        } => ir_engine::compare(
            db,
            &against,
            &symbol,
            helper.as_deref(),
            stable_read.as_deref(),
            smt,
        ),
        Action::Review { base, head, root } => ir_engine::review(&root, db, &base, head.as_deref()),
        Action::Simulate {
            symbol,
            target,
            move_units,
            move_state,
        } => query(
            db,
            Query::Simulate(
                &symbol,
                ir_engine::SimulationRequest {
                    target: target.as_deref(),
                    units: &move_units,
                    state: move_state,
                },
            ),
        ),
        Action::Realize {
            left,
            right,
            candidate,
        } => query(db, Query::Realize(&left, right.as_deref(), candidate)),
        Action::Pattern {
            left,
            right,
            candidate,
        } => query(db, Query::Pattern(&left, right.as_deref(), candidate)),
        Action::SimilarAbstractions {
            symbol,
            candidate,
            limit,
        } => query(db, Query::SimilarAbstractions(&symbol, candidate, limit)),
        Action::Abstractions { symbol } => query(db, Query::Abstractions(&symbol)),
        Action::Assignments { symbol } => query(db, Query::Assignments(&symbol)),
        Action::Responsibilities { symbol } => query(db, Query::Responsibilities(&symbol)),
        Action::Architecture { symbol } => query(db, Query::Architecture(&symbol)),
        Action::Propose {
            symbol,
            helper,
            stable_read,
        } => ir_engine::propose(db, &symbol, helper.as_deref(), stable_read.as_deref()),
        Action::Sites { name } => query(db, Query::Sites(&name)),
    }
}
fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Action::Mcp { root } = cli.command {
        return mcp::serve(root, cli.db);
    }
    let out = std::io::stdout().lock();
    match run(&cli.db, cli.command) {
        Ok(value) => serde_json::to_writer_pretty(out, &value)?,
        Err(e) => {
            eprintln!("{}", serde_json::json!({"api":1,"error":format!("{e:#}")}));
            std::process::exit(1)
        }
    }
    println!();
    Ok(())
}
