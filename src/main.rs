use claimwatch::gemini::{GREETING, Gemini, SMOKE_GENERATION};
use claimwatch::hosted;
use std::env;
use std::process::ExitCode;

const HELP: &str = "Usage: claimwatch [--help | smoke]\n\nCommands:\n  smoke    Verify that Gemini returns a text response.";

fn main() -> ExitCode {
    let args = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned());
    match run(args, smoke) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    mut args: impl Iterator<Item = String>,
    smoke: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    match (args.next().as_deref(), args.next()) {
        (Some("--help"), None) => Ok(HELP.into()),
        (Some("smoke"), None) => smoke(),
        _ => Err("Expected --help or smoke. Run claimwatch --help for usage.".into()),
    }
}

fn smoke() -> Result<String, String> {
    if let Some(url) = hosted::configured_url() {
        let reply = hosted::request(&url, "smoke").map_err(|error| error.to_string())?;
        if reply.text.is_none() {
            return Err(format!(
                "Gemini returned no answer text. Request ID {}.",
                reply.request_id
            ));
        }
        return Ok(format!(
            "GEMINI_OK model={} elapsed_ms={} request_id={}",
            reply.model, reply.elapsed_ms, reply.request_id
        ));
    }
    let gemini = Gemini::from_env().map_err(|error| error.to_string())?;
    let generated = gemini
        .generate(GREETING, SMOKE_GENERATION)
        .map_err(|error| error.to_string())?;
    if generated.text.is_none() {
        return Err("Gemini returned no answer text.".into());
    }
    Ok(format!(
        "GEMINI_OK model={} elapsed_ms={}",
        gemini.model(),
        generated.elapsed.as_millis()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_succeeds_without_reading_configuration_or_sending() {
        let output = run(["--help"].into_iter().map(str::to_owned), || {
            panic!("help must not run smoke")
        })
        .unwrap();
        assert!(output.contains("Usage: claimwatch"));
        assert!(output.contains("smoke"));
    }
}
