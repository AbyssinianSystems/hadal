//! hcl-workflow validate|plan FILE [-var name=value]...

use hcl_workflow::{parse_workflow, plan};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

fn fail(errs: &[String]) -> ExitCode {
    for e in errs {
        eprintln!("error: {e}");
    }
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(verb), Some(file)) = (args.first(), args.get(1)) else {
        eprintln!("usage: hcl-workflow validate|plan FILE [-var name=value]...");
        return ExitCode::from(2);
    };
    let mut overrides = BTreeMap::new();
    let mut rest = args[2..].iter();
    while let Some(a) = rest.next() {
        match (a.as_str(), rest.next().and_then(|kv| kv.split_once('='))) {
            ("-var", Some((k, v))) => {
                overrides.insert(k.to_string(), v.to_string());
            }
            _ => return fail(&[format!("bad argument `{a}`")]),
        }
    }
    let path = Path::new(file);
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => return fail(&[format!("{file}: {e}")]),
    };
    let wf = match parse_workflow(&src) {
        Ok(wf) => wf,
        Err(errs) => return fail(&errs),
    };
    let errs = plan::validate(&wf);
    if !errs.is_empty() {
        return fail(&errs);
    }
    let vars = match plan::resolve_vars(&wf, &overrides) {
        Ok(v) => v,
        Err(errs) => return fail(&errs),
    };
    let scope = plan::LoadScope { vars, base_dir: path.parent().unwrap_or(Path::new(".")).to_path_buf() };
    let plans = match plan::plan(&wf, &scope) {
        Ok(p) => p,
        Err(errs) => return fail(&errs),
    };
    if verb == "validate" {
        println!("ok: {} source(s), {} build(s), {} policy(ies)", wf.sources.len(), wf.builds.len(), wf.policies.len());
        return ExitCode::SUCCESS;
    }
    for p in &plans {
        println!("build \"{}\": {} input(s), {} task(s)", p.build, p.inputs.len(), p.tasks.len());
        for t in &p.tasks {
            let name = t.input.file_name().unwrap_or_default().to_string_lossy();
            let detail: Vec<String> = t.detail.iter().map(|(k, v)| format!("{k}={v}")).collect();
            println!("  + {:<20} {:<20} {}", name, t.item, detail.join(" "));
        }
        for pz in &p.pauses {
            println!("  || pause {pz}");
        }
        for (kind, attrs) in &p.post {
            let detail: Vec<String> = attrs.iter().map(|(k, v)| format!("{k}={v}")).collect();
            println!("  > post-processor {kind} {}", detail.join(" "));
        }
    }
    ExitCode::SUCCESS
}
