//! woodcut — 1D cutting-stock optimizer.
//!
//! Cuts pieces of predefined lengths from a user-defined number of planks
//! while minimising waste. Because all planks are identical, waste is
//! minimised by using as few planks as possible; the program searches for
//! the cutting plan with the smallest possible plank count.

use std::env;
use std::io::{self, BufRead, Write};
use std::time::Instant;

const EPS: f64 = 1e-9;
const NODE_LIMIT: u64 = 2_000_000;
const TIME_LIMIT_MS: u128 = 5_000;
const BAR_WIDTH: usize = 56;
const MAX_PIECES: usize = 100_000;

// ---------------- model ----------------

#[derive(Clone, Debug)]
struct Plank {
    length: f64,
    pieces: Vec<f64>,
}

impl Plank {
    fn new(length: f64) -> Self {
        Plank {
            length,
            pieces: Vec::new(),
        }
    }

    /// Total piece material on this plank.
    fn material(&self) -> f64 {
        self.pieces.iter().sum()
    }

    /// Length consumed: pieces + one kerf per piece (one cut per piece).
    fn used(&self, kerf: f64) -> f64 {
        self.material() + kerf * self.pieces.len() as f64
    }

    fn remaining(&self, kerf: f64) -> f64 {
        self.length - self.used(kerf)
    }

    fn fits(&self, piece: f64, kerf: f64) -> bool {
        self.used(kerf) + piece + kerf <= self.length + EPS
    }

    fn add(&mut self, piece: f64) {
        self.pieces.push(piece);
    }
}

// ---------------- parsing ----------------

fn parse_len(s: &str) -> Result<f64, String> {
    let v: f64 = s
        .trim()
        .parse()
        .map_err(|_| format!("'{s}' is not a number"))?;
    if !v.is_finite() || v <= 0.0 {
        return Err(format!("'{s}' must be a positive finite number"));
    }
    Ok(v)
}

fn parse_kerf(s: &str) -> Result<f64, String> {
    let v: f64 = s
        .trim()
        .parse()
        .map_err(|_| format!("'{s}' is not a number"))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!("'{s}' must be a non-negative finite number"));
    }
    Ok(v)
}

fn parse_count(s: &str) -> Result<usize, String> {
    let v: usize = s
        .trim()
        .parse()
        .map_err(|_| format!("'{s}' is not a whole number"))?;
    if v == 0 {
        return Err("count must be at least 1".to_string());
    }
    Ok(v)
}

/// Parse a piece list like "1200 2x800, 3x450 300"  (NxL = N pieces of length L).
fn parse_pieces(input: &str) -> Result<Vec<f64>, String> {
    let mut out = Vec::new();
    for tok in input.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        if tok.is_empty() {
            continue;
        }
        let parts: Vec<&str> = tok.split(|c| c == 'x' || c == 'X' || c == '*').collect();
        match parts.len() {
            1 => out.push(parse_len(tok)?),
            2 => {
                let n = parse_count(parts[0]).map_err(|e| format!("in '{tok}': {e}"))?;
                let l = parse_len(parts[1])?;
                if out.len() + n > MAX_PIECES {
                    return Err(format!("too many pieces (max {MAX_PIECES})"));
                }
                out.extend(std::iter::repeat(l).take(n));
            }
            _ => return Err(format!("invalid piece spec '{tok}' (use L or NxL)")),
        }
    }
    Ok(out)
}

// ---------------- solvers ----------------

/// Fast heuristic: Best-Fit Decreasing. Gives a good starting plan.
fn best_fit_decreasing(pieces_desc: &[f64], plank_len: f64, kerf: f64) -> Vec<Plank> {
    let mut planks: Vec<Plank> = Vec::new();
    for &p in pieces_desc {
        // choose the plank that will be left with the least remaining space
        let mut best: Option<usize> = None;
        let mut best_rem = f64::INFINITY;
        for (i, pl) in planks.iter().enumerate() {
            if pl.fits(p, kerf) {
                let r = pl.remaining(kerf);
                if r < best_rem {
                    best_rem = r;
                    best = Some(i);
                }
            }
        }
        match best {
            Some(i) => planks[i].add(p),
            None => {
                let mut pl = Plank::new(plank_len);
                pl.add(p);
                planks.push(pl);
            }
        }
    }
    planks
}

/// Exact branch-and-bound search for the fewest possible planks.
/// Starts from the heuristic plan and proves optimality unless it hits
/// NODE_LIMIT / TIME_LIMIT_MS (then the best plan found so far is used).
struct ExactSolver {
    plank_len: f64,
    kerf: f64,
    lb_global: usize,
    best: Vec<Plank>,
    nodes: u64,
    start: Instant,
    aborted: bool,
    proven: bool,
}

impl ExactSolver {
    fn new(plank_len: f64, kerf: f64, best: Vec<Plank>, lb_global: usize) -> Self {
        ExactSolver {
            plank_len,
            kerf,
            lb_global,
            best,
            nodes: 0,
            start: Instant::now(),
            aborted: false,
            proven: false,
        }
    }

    fn dfs(&mut self, pieces: &[f64], i: usize, open: &mut Vec<Plank>, remaining: f64) {
        self.nodes += 1;
        if self.aborted || self.proven {
            return;
        }
        if self.nodes >= NODE_LIMIT
            || (self.nodes % 2048 == 0 && self.start.elapsed().as_millis() > TIME_LIMIT_MS)
        {
            self.aborted = true;
            return;
        }
        // cannot beat the best plan from here
        if open.len() >= self.best.len() {
            return;
        }
        if i == pieces.len() {
            self.best = open.clone();
            if self.best.len() == self.lb_global {
                self.proven = true; // matches the absolute lower bound — stop
            }
            return;
        }
        // optimistic lower bound (ignores kerf) on total planks needed
        let lb = open.len() + (remaining / self.plank_len).ceil() as usize;
        if lb >= self.best.len() {
            return;
        }

        let p = pieces[i];

        // try already-open planks, tightest fit first, skip equal remainders
        let mut cand: Vec<usize> = (0..open.len()).filter(|&j| open[j].fits(p, self.kerf)).collect();
        cand.sort_by(|&a, &b| {
            open[a]
                .remaining(self.kerf)
                .partial_cmp(&open[b].remaining(self.kerf))
                .unwrap()
        });
        let mut tried: Vec<f64> = Vec::with_capacity(cand.len());
        for j in cand {
            let rem = open[j].remaining(self.kerf);
            if tried.iter().any(|&r| (r - rem).abs() < EPS) {
                continue; // symmetric branch, already explored
            }
            tried.push(rem);
            open[j].add(p);
            self.dfs(pieces, i + 1, open, remaining - p);
            open[j].pieces.pop();
            if self.aborted || self.proven {
                return;
            }
        }

        // ... or put the piece on a fresh plank
        let mut pl = Plank::new(self.plank_len);
        pl.add(p);
        open.push(pl);
        self.dfs(pieces, i + 1, open, remaining - p);
        open.pop();
    }
}

// ---------------- output ----------------

fn fmt(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.2}")
    }
}

/// ASCII bar of a plank: '#' pieces, '|' kerf, '.' offcut.
fn bar(plank: &Plank, kerf: f64) -> String {
    let mut s = String::with_capacity(BAR_WIDTH);
    let scale = BAR_WIDTH as f64 / plank.length;
    for &p in &plank.pieces {
        let n = ((p * scale).round() as usize).max(1);
        for _ in 0..n {
            s.push('#');
        }
        if kerf > 0.0 {
            let k = (kerf * scale).round() as usize;
            for _ in 0..k {
                s.push('|');
            }
        }
    }
    while s.len() < BAR_WIDTH {
        s.push('.');
    }
    s.truncate(BAR_WIDTH);
    s
}

fn print_plan(plan: &[Plank], available: usize, kerf: f64, proven: bool) {
    let mut offcuts = 0.0;
    let mut kerf_loss = 0.0;
    let mut material = 0.0;

    println!("\n===== CUTTING PLAN — {} plank(s) =====", plan.len());
    for (i, pl) in plan.iter().enumerate() {
        let waste = pl.remaining(kerf).max(0.0);
        offcuts += waste;
        kerf_loss += kerf * pl.pieces.len() as f64;
        material += pl.material();

        println!("\nPlank {:>2}: [{}]", i + 1, bar(pl, kerf));
        let cuts: Vec<String> = pl.pieces.iter().map(|&p| fmt(p)).collect();
        println!("          cuts: {}", cuts.join(" + "));
        println!(
            "          used {} (+ {} kerf) -> offcut {}",
            fmt(pl.material()),
            fmt(kerf * pl.pieces.len() as f64),
            fmt(waste)
        );
    }

    let used_len: f64 = plan.iter().map(|p| p.length).sum();
    println!("\n===== SUMMARY =====");
    println!("  pieces total : {}", fmt(material));
    println!("  kerf loss    : {}", fmt(kerf_loss));
    println!(
        "  offcut waste : {} ({:.1}% of the used planks)",
        fmt(offcuts),
        100.0 * offcuts / used_len
    );
    if plan.len() <= available {
        println!(
            "  planks       : {} needed / {} available -> {} full plank(s) left over",
            plan.len(),
            available,
            available - plan.len()
        );
    } else {
        println!(
            "  planks       : {} needed / {} available -> NOT ENOUGH PLANKS (short by {})",
            plan.len(),
            available,
            plan.len() - available
        );
    }
    if proven {
        println!("  optimality   : proven minimum — no plan with less waste exists");
    } else {
        println!("  optimality   : best plan found within the search limit (very likely optimal)");
    }
}

// ---------------- input ----------------

fn prompt(msg: &str) -> String {
    print!("{msg}");
    let _ = io::stdout().flush();
    let mut s = String::new();
    let n = io::stdin().lock().read_line(&mut s).unwrap_or(0);
    if n == 0 {
        eprintln!("\nend of input");
        std::process::exit(1);
    }
    s.trim().to_string()
}

fn ask<T>(msg: &str, parse: impl Fn(&str) -> Result<T, String>) -> T {
    loop {
        let s = prompt(msg);
        match parse(&s) {
            Ok(v) => return v,
            Err(e) => eprintln!("  ! {e}"),
        }
    }
}

fn print_help() {
    println!(
        "woodcut — minimal-waste cutting planner (1D cutting-stock problem)

USAGE:
    woodcut [OPTIONS]        values not given as options are asked interactively

OPTIONS:
    -l, --length <L>     length of one plank (any unit — be consistent)
    -n, --planks <N>     how many planks you have
    -k, --kerf <K>       saw kerf / blade width (default: 0)
    -p, --pieces <LIST>  pieces to cut: lengths separated by spaces/commas,
                         'NxL' means N pieces of length L
                         example: -p \"1200 2x800 3x450, 300\"
    -h, --help           show this help

EXAMPLES:
    woodcut -l 2400 -n 6 -k 3 -p \"1200 2x800 600 3x450 300\"
    woodcut                 # fully interactive

The program packs the pieces into as few planks as possible (fewest planks =
least waste), prints a cutting plan with a bar diagram and reports offcuts,
kerf loss and left-over planks."
    );
}

// ---------------- main ----------------

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let interactive = args.is_empty();

    let mut length: Option<f64> = None;
    let mut nplanks: Option<usize> = None;
    let mut kerf: Option<f64> = None;
    let mut pieces: Option<Vec<f64>> = None;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].clone();
        let val = |i: &mut usize| -> Result<String, String> {
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            "-l" | "--length" | "--plank-length" => length = Some(parse_len(&val(&mut i)?)?),
            "-n" | "--planks" => nplanks = Some(parse_count(&val(&mut i)?)?),
            "-k" | "--kerf" => kerf = Some(parse_kerf(&val(&mut i)?)?),
            "-p" | "--pieces" => pieces = Some(parse_pieces(&val(&mut i)?)?),
            other => return Err(format!("unknown argument '{other}' (try --help)")),
        }
        i += 1;
    }

    if interactive {
        println!("=== woodcut — minimal-waste cutting planner ===\n");
    }

    let length = match length {
        Some(v) => v,
        None => ask("Plank length: ", parse_len),
    };
    let nplanks = match nplanks {
        Some(v) => v,
        None => ask("Number of planks available: ", parse_count),
    };
    let kerf = match kerf {
        Some(v) => v,
        None if interactive => loop {
            let s = prompt("Saw kerf (blade width) [0]: ");
            if s.is_empty() {
                break 0.0;
            }
            match parse_kerf(&s) {
                Ok(v) => break v,
                Err(e) => eprintln!("  ! {e}"),
            }
        },
        None => 0.0,
    };
    let mut pieces = match pieces {
        Some(v) => v,
        None => ask("Pieces to cut (e.g. 1200 2x800 3x450): ", parse_pieces),
    };

    if pieces.is_empty() {
        return Err("no pieces to cut".to_string());
    }
    for &p in &pieces {
        if p + kerf > length + EPS {
            return Err(format!(
                "piece {} does not fit on a plank of length {} (kerf {})",
                fmt(p),
                fmt(length),
                fmt(kerf)
            ));
        }
    }

    // longest first
    pieces.sort_by(|a, b| b.partial_cmp(a).unwrap());

    println!(
        "\nInput: plank length {}, {} plank(s) available, kerf {}, {} piece(s), total material {}",
        fmt(length),
        nplanks,
        fmt(kerf),
        pieces.len(),
        fmt(pieces.iter().sum())
    );

    let total: f64 = pieces.iter().sum();
    // absolute minimum number of planks (material bound, kerf ignored)
    let lb_global = (total / length).ceil() as usize;

    let heuristic = best_fit_decreasing(&pieces, length, kerf);
    let (plan, proven) = if heuristic.len() == lb_global {
        (heuristic, true) // cannot possibly do better
    } else {
        let mut solver = ExactSolver::new(length, kerf, heuristic, lb_global);
        let mut open: Vec<Plank> = Vec::new();
        solver.dfs(&pieces, 0, &mut open, total);
        let proven = solver.proven || !solver.aborted;
        (solver.best, proven)
    };

    print_plan(&plan, nplanks, kerf, proven);
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
