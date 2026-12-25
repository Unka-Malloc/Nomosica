use nomosica::efficiency::EfficiencyInput;
use nomosica::efficiency::evaluate_efficiency;
use nomosica::model::TurnFacts;
use nomosica::protocol::handle_line;
use nomosica::regulator::{BindAnchorRequest, Governor};
use nomosica::store::Store;
use nomosica::synthesizer::HeuristicSynthesizer;
use std::env;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "nomosica: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage();
        return Ok(());
    };
    if matches!(cmd, "-h" | "--help" | "help") {
        print_usage();
        return Ok(());
    }

    if matches!(cmd, "efficiency" | "evaluate-efficiency") {
        let raw = flag_value(&args, "--json").ok_or("missing --json <EfficiencyInput>")?;
        let input: EfficiencyInput = serde_json::from_str(&raw)?;
        let out = evaluate_efficiency(&input)?;
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    let db_path = flag_value(&args, "--db").ok_or("missing required --db <sqlite-path>")?;
    let store = Store::open(db_path)?;
    let mut gov = Governor::new(store);
    gov.seed_defaults()?;

    match cmd {
        "serve" => {
            let stdin = io::stdin();
            let mut stdout = io::stdout().lock();
            for line in stdin.lock().lines() {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                let resp = handle_line(&mut gov, &line);
                serde_json::to_writer(&mut stdout, &resp)?;
                stdout.write_all(b"\n")?;
                stdout.flush()?;
            }
        }
        "bind" => {
            let raw = flag_value(&args, "--json").ok_or("missing --json <BindAnchorRequest>")?;
            let req: BindAnchorRequest = serde_json::from_str(&raw)?;
            let out = gov.bind_anchor(req)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        "bundle" => {
            let aid = flag_value(&args, "--anchor").ok_or("missing --anchor <id>")?;
            let pod = flag_value(&args, "--pod").unwrap_or_else(|| "default-pod".into());
            let out = gov.compile_bundle(&aid, &pod)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        "evaluate" => {
            let aid = flag_value(&args, "--anchor").ok_or("missing --anchor <id>")?;
            let raw = flag_value(&args, "--json").ok_or("missing --json <TurnFacts>")?;
            let facts: TurnFacts = serde_json::from_str(&raw)?;
            let out = gov.evaluate_turn(&aid, facts, &HeuristicSynthesizer)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        "anchor" => {
            let aid = flag_value(&args, "--anchor").ok_or("missing --anchor <id>")?;
            let out = gov.store.get_anchor(&aid)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        "snapshot" => {
            let out = gov.evaluation_snapshot()?;
            if args.iter().any(|arg| arg == "--openmetrics") {
                print!("{}", out.to_openmetrics());
            } else {
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
        }
        other => return Err(format!("unknown subcommand: {other}").into()),
    }
    Ok(())
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn print_usage() {
    println!(
        "Usage: nomosica <serve|bind|bundle|evaluate|anchor|snapshot> --db <sqlite-path> [--anchor <id>] [--pod <id>] [--json <payload>] [--openmetrics]
       nomosica efficiency --json <EfficiencyInput>"
    );
}
