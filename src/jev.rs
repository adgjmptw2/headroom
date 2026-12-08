//! Jev (OpenCode Go's decision model), only when asked for (`--use-jev`). Its key is read from the `OPENCODE_API_KEY`
//! environment variable alone (no other program's login files), sent to opencode.ai only, and never printed or kept.
//! Any failure falls back to the rules.

use serde_json::{Value, json};

use crate::router::StartAnswers;

const HOST: &str = "opencode.ai";
const PATH: &str = "/inference/go/systemone/v1/systemone";
const MODEL: &str = "jev-1.14";
const MAX_BODY: usize = 256 * 1024;

fn key() -> Option<String> {
    std::env::var("OPENCODE_API_KEY").ok().filter(|k| !k.trim().is_empty())
}

/// Asks Jev `questions` about `state`; why not, when there is no key or the call fails.
pub fn ask(state: &str, questions: &Value) -> Result<Value, String> {
    let mut key = key().ok_or("OPENCODE_API_KEY 없음")?;
    let body = json!({ "model": MODEL, "state": state, "questions": questions }).to_string();
    let sent = crate::net::https("Jev", HOST, "POST", PATH, &key, Some(body.as_bytes()), MAX_BODY);
    // SAFETY: zero bytes are valid UTF-8; the key is not kept once sent.
    unsafe { key.as_bytes_mut().fill(0) };
    let (status, out) = sent?;
    if status != 200 {
        return Err(format!("Jev HTTP {status}"));
    }
    serde_json::from_slice(&out).map_err(|e| format!("Jev 응답을 못 읽음: {e}"))
}

/// The start questions, as `jev.py` asks them.
pub fn start_questions() -> Value {
    json!({
        "need_plan": {"type": "noul", "instructions": "Is this task big or risky enough to need a separate plan before coding? A typo, a copy change or a one- or two-line fix is not."},
        "depth": {"type": "choice", "instructions": "How much reasoning depth does this task need?", "criteria": {
            "high": "Ordinary work: a feature, a bug fix, a UI change",
            "xhigh": "Hard work: concurrency, security, data migration, a design change across several modules"}},
        "review": {"type": "choice", "instructions": "How should the changed code be reviewed?", "criteria": {
            "carbon": "Trivial change: copy, style, a one-line setting",
            "astra": "Ordinary change: the logic changes",
            "astra+neon": "Risky change: money, security, data, concurrency, or a large change"}}
    })
}

/// The one next-step question (the grey zone only).
pub fn next_question() -> Value {
    json!({"next": {"type": "choice", "instructions": "Fix the remaining findings once more, or ask the person?", "criteria": {
        "fix": "Bugs the code can fix directly", "ask": "Needs a product or requirements decision"}}})
}

/// A yes/no answer and how sure (a "noul" below 0.5 is a no, as sure as it is far from 0.5).
fn noul(item: &Value) -> Option<(bool, f64)> {
    let p = item.get("noul")?.as_f64()?;
    Some(if p >= 0.5 { (true, p) } else { (false, 1.0 - p) })
}

/// A choice and the probability given to it.
fn choice(item: &Value) -> Option<(String, f64)> {
    let c = item.get("choice")?;
    let c = c.as_str().map(str::to_owned).unwrap_or_else(|| c.to_string());
    let p = item
        .get("probabilities")
        .and_then(|ps| ps.get(&c))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    Some((c, p))
}

fn answer<'a>(data: &'a Value, id: &str) -> Option<&'a Value> {
    data.get("answers")?.get(id)
}

/// The start answers in Jev's reply (missing or unreadable ones left out).
pub fn start_answers(data: &Value) -> StartAnswers {
    StartAnswers {
        need_plan: answer(data, "need_plan").and_then(noul),
        depth: answer(data, "depth").and_then(choice),
        review: answer(data, "review").and_then(choice),
    }
}

/// The next-step answer: `fix` or `ask`, and how sure.
pub fn next_answer(data: &Value) -> Option<(String, f64)> {
    answer(data, "next").and_then(choice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_answers_as_jev_sends_them() {
        let data = json!({"answers": {
            "need_plan": {"type": "noul", "noul": 0.2},
            "depth": {"type": "choice", "choice": "high", "probabilities": {"high": 0.67, "xhigh": 0.33}},
            "review": {"type": "choice", "choice": "astra"}
        }});
        let a = start_answers(&data);
        assert_eq!(a.need_plan, Some((false, 0.8)));
        assert_eq!(a.depth, Some(("high".into(), 0.67)));
        assert_eq!(a.review, Some(("astra".into(), 0.0)), "no probability: not sure at all");
        assert_eq!(next_answer(&json!({"answers": {}})), None);
    }
}
