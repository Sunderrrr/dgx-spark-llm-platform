//! `_validate_vllm_args`, `_flags_for` and `_repo_id_of` of runner.py.
use crate::flags;
use regex::Regex;
use std::sync::OnceLock;

/// The allow-lists of an engine: (bool flags, value flags).
pub fn flags_for(engine: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match engine {
        "exllamav3" => (flags::EXL3_BOOL_FLAGS, flags::EXL3_VALUE_FLAGS),
        "llamacpp" => (flags::LLAMA_BOOL_FLAGS, flags::LLAMA_VALUE_FLAGS),
        "ds4" => (flags::DS4_BOOL_FLAGS, flags::DS4_VALUE_FLAGS),
        "edge0" => (flags::EDGE0_BOOL_FLAGS, flags::EDGE0_VALUE_FLAGS),
        "ocr" => (flags::OCR_BOOL_FLAGS, flags::OCR_VALUE_FLAGS),
        _ => (flags::BOOL_FLAGS, flags::VALUE_FLAGS),
    }
}

/// `_repo_id_of`: the HF repository of an id or of a cache snapshot path.
pub fn repo_id_of(hf_id: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"models--([^/]+?)--(.+?)/snapshots/").expect("static regex"));
    match re.captures(hf_id) {
        Some(c) => format!("{}/{}", &c[1], &c[2]),
        None => hf_id.to_string(),
    }
}

/// The ONE argument tokenizer of the runner. Chat launches, OCR, decisions and
/// the allowlist all use it, so a quoted value with spaces means the same thing
/// everywhere (two tokenizers used to disagree: `split_whitespace` here vs
/// `shell_words` in the decisions path — audit run-6).
pub fn shell_words(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in raw.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {
                cur.push(c);
                any = true;
            }
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                any = true;
            }
            None if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            None => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `_validate_vllm_args(extra, engine, hf_id)`: Ok(tokens) or the refusal.
pub fn validate_args(extra: &str, engine: &str, hf_id: &str) -> Result<Vec<String>, String> {
    let tokens = shell_words(extra);
    validate_tokens(&tokens, engine, hf_id)?;
    Ok(tokens)
}

/// Validate an already-tokenized argument vector (decisions uses `cfg.args`).
pub fn validate_tokens(tokens: &[String], engine: &str, hf_id: &str) -> Result<(), String> {
    let (bools, values) = flags_for(engine);
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        // Binary-selection pseudo-flags (`BIN_FLAG_PATHS`) are resolved by
        // `start_process` for host binaries only: `vllm-docker` always serves
        // its pinned image and OCR forwards arguments to ocr-recreate.sh, so
        // accepting one of those flags there would promise a version that is
        // never selected.
        if matches!(engine, "vllm-docker" | "ocr")
            && flags::BIN_FLAG_PATHS.iter().any(|(flag, _, _)| *flag == tok)
        {
            return Err(format!(
                "flag {tok} selects a host binary and is not supported for engine {engine}"
            ));
        }
        // One branch for every flag that consumes nothing: clippy flags two
        // identical blocks, and they were identical by construction.
        if bools.contains(&tok)
            || (tok == "--trust-remote-code" && flags::TRUST_RC_MODELS.contains(&repo_id_of(hf_id).as_str()))
        {
            i += 1;
        } else if values.contains(&tok) {
            if i + 1 >= tokens.len() || tokens[i + 1].starts_with("--") {
                return Err(format!("flag {tok} requires a value"));
            }
            i += 2;
        } else {
            return Err(format!("flag not allowed: {tok}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_value_with_spaces_is_one_token_everywhere() {
        let tokens = validate_args("--chat-template-kwargs '{\"enable_thinking\": false}'", "llamacpp", "org/model").unwrap();
        assert_eq!(tokens, vec!["--chat-template-kwargs", "{\"enable_thinking\": false}"]);
        // The decisions path hands the SAME token vector to validate_tokens.
        assert!(validate_tokens(&tokens, "llamacpp", "org/model").is_ok());
    }

    #[test]
    fn binary_selection_flags_are_refused_where_they_cannot_take_effect() {
        for engine in ["vllm-docker", "ocr"] {
            let err = validate_args("--vllm-035", engine, "org/model").expect_err("must be refused");
            assert!(err.contains("host binary"), "unexpected refusal for {engine}: {err}");
        }
        assert!(validate_args("--vllm-035", "vllm", "org/model").is_ok());
        assert!(validate_args("--vllm-032", "vllm", "org/model").is_ok());
    }
}
