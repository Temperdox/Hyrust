//! The local Ollama: chat requests whose answers are held to a JSON schema
//! (Ollama's structured outputs: `format` is the schema). A translation
//! runs its own Ollama server ([`Own`]), set to answer several requests
//! side by side, and leaves the person's own Ollama and its settings alone.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const ADDRESS: &str = "http://127.0.0.1:11434";

/// The tokens one request may hold, question and answer together.
const CONTEXT: u32 = 8192;

/// The most requests answered side by side. Measured on an RTX 4070 SUPER:
/// three give all the card has (about 160 tokens a second); four and six
/// give no more, and take more of its memory.
const MOST_SIDE_BY_SIDE: u64 = 3;

/// About how many tokens a text is, on the high side: Japanese is near one
/// a character, English and JSON about a third.
fn tokens(text: &str) -> u32 {
    let (wide, rest) = text.chars().fold((0u32, 0u32), |(w, r), c| if c.is_ascii() { (w, r + 1) } else { (w + 1, r) });
    wide * 12 / 10 + rest * 4 / 10
}

pub struct Ollama {
    http: reqwest::blocking::Client,
    pub address: String,
    pub model: String,
}

/// How an answer that was not the JSON asked for is said.
pub const BROKEN: &str = "Ollama's answer was not the JSON asked for";

/// Whether an error is an answer that was not the JSON asked for (cut off,
/// most often, or a model that kept repeating itself), which asking for
/// less can mend.
pub fn broken(e: &str) -> bool {
    e.starts_with(BROKEN)
}

/// Whether Ollama stopped the answer because the model was repeating
/// itself ("prediction aborted, token repeat limit reached"): a fault in
/// that one answer, not in Ollama.
fn looped(e: &str) -> bool {
    e.starts_with("Ollama: ") && (e.contains("repeat limit") || e.contains("prediction aborted"))
}

impl Ollama {
    pub fn new(address: &str, model: &str) -> Result<Self, String> {
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            // another thread may win the race; either way a provider is set
            let _ = rustls::crypto::CryptoProvider::install_default(rustls_rustcrypto::provider());
        }
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            // a big batch on a busy card can take minutes
            .timeout(Duration::from_secs(900))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { http, address: address.trim_end_matches('/').to_string(), model: model.to_string() })
    }

    /// Is Ollama answering?
    pub fn up(&self) -> bool {
        self.http.get(format!("{}/api/version", self.address)).timeout(Duration::from_secs(3)).send().is_ok_and(|r| r.status().is_success())
    }

    /// Answering, or started (`ollama serve`, hidden) and waited for. The
    /// person pressed Translate: starting it is what they asked for.
    pub fn start_if_needed(&self) -> Result<(), String> {
        if self.up() {
            return Ok(());
        }
        let mut cmd = serve_command();
        cmd.spawn().map_err(|e| format!("Ollama is not running and could not be started: {e}"))?;
        if self.wait_up(Duration::from_secs(30)) { Ok(()) } else { Err("Ollama was started but did not answer in 30 seconds".into()) }
    }

    fn wait_up(&self, most: Duration) -> bool {
        let since = Instant::now();
        while since.elapsed() < most {
            std::thread::sleep(Duration::from_millis(300));
            if self.up() {
                return true;
            }
        }
        false
    }

    /// Load the model as a translation uses it, and say whether all of
    /// it is on the graphics card.
    fn load(&self) -> Result<bool, String> {
        let body = json!({ "model": self.model, "stream": false, "messages": [{ "role": "user", "content": "." }], "options": { "num_ctx": CONTEXT, "num_predict": 1 } });
        self.http.post(format!("{}/api/chat", self.address)).json(&body).send().map_err(|e| format!("Ollama: {e}"))?;
        let ps: Value = self.http.get(format!("{}/api/ps", self.address)).send().and_then(|r| r.json()).map_err(|e| format!("Ollama: {e}"))?;
        let m = ps["models"].as_array().and_then(|m| m.first()).ok_or("Ollama did not load the model")?;
        Ok(m["size_vram"].as_u64().unwrap_or(0) >= m["size"].as_u64().unwrap_or(u64::MAX))
    }

    /// Take the model off the graphics card now, rather than in five
    /// minutes, so a game started next has all of it.
    pub fn unload(&self) {
        let _ = self.http.post(format!("{}/api/generate", self.address)).json(&json!({ "model": self.model, "keep_alive": 0 })).timeout(Duration::from_secs(20)).send();
    }

    /// The models Ollama has.
    pub fn models(&self) -> Result<Vec<String>, String> {
        let v: Value = self.http.get(format!("{}/api/tags", self.address)).send().and_then(|r| r.json()).map_err(|e| e.to_string())?;
        Ok(v["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str().map(str::to_string)).collect())
    }

    /// Ask, with `system` and `user`, for an answer shaped by `schema`. An
    /// answer that is not that JSON (most often one cut off at `most`
    /// tokens) is an error that starts with [`BROKEN`]: asking for less
    /// can mend it, unlike Ollama not answering. So is a model caught
    /// repeating itself, once it has been asked again with more freedom
    /// (higher temperature, a stronger repeat penalty).
    pub fn ask(&self, system: &str, user: &str, schema: &Value, most: u32) -> Result<Value, String> {
        // a question that leaves no room for its answer would be cut at its
        // start without a word: asking for less mends it
        let room = CONTEXT.saturating_sub(tokens(system) + tokens(user));
        if room < 256 {
            return Err(format!("{BROKEN}: the question is too long"));
        }
        let most = most.clamp(256, room);
        match self.ask_with(system, user, schema, most, 0.2, 1.05) {
            Err(e) if looped(&e) => match self.ask_with(system, user, schema, most, 0.6, 1.2) {
                Err(e) if looped(&e) => Err(format!("{BROKEN}: the model kept repeating itself ({})", e.trim_start_matches("Ollama: "))),
                other => other,
            },
            other => other,
        }
    }

    fn ask_with(&self, system: &str, user: &str, schema: &Value, most: u32, temperature: f32, repeat_penalty: f32) -> Result<Value, String> {
        let body = json!({
            "model": self.model,
            "stream": false,
            "format": schema,
            // an answer that runs on (a model repeating itself) is cut off
            // rather than filling the card for minutes
            "options": { "temperature": temperature, "num_ctx": CONTEXT, "num_predict": most, "repeat_penalty": repeat_penalty },
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user },
            ],
        });
        let r = self.http.post(format!("{}/api/chat", self.address)).json(&body).send().map_err(|e| format!("Ollama: {e}"))?;
        let status = r.status();
        let v: Value = r.json().map_err(|e| format!("Ollama: {e}"))?;
        if !status.is_success() {
            return Err(format!("Ollama: {}", v["error"].as_str().unwrap_or(status.as_str())));
        }
        let text = v["message"]["content"].as_str().ok_or("Ollama gave no answer")?;
        serde_json::from_str(text).map_err(|e| {
            if let Ok(dir) = std::env::var("HYRUST_LOCALIZE_DEBUG") {
                let _ = std::fs::write(std::path::Path::new(&dir).join(format!("bad-answer-{}.txt", std::process::id())), text);
            }
            format!("{BROKEN}: {e}")
        })
    }
}

/// `ollama serve`, hidden.
fn serve_command() -> std::process::Command {
    let program = std::env::var_os("LOCALAPPDATA")
        .map(|d| std::path::PathBuf::from(d).join("Programs").join("Ollama").join("ollama.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "ollama".into());
    let mut cmd = std::process::Command::new(program);
    cmd.arg("serve").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // no console window
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// The translation's own Ollama server, on a port of its own, set to
/// answer several requests at once (flash attention and an 8-bit cache
/// make each one take half the memory). It ends, with the model runner it
/// started, when this is dropped (or when the app ends: a job object).
pub struct Own {
    child: std::process::Child,
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
}

// the job handle is only closed, from whichever thread drops it
unsafe impl Send for Own {}

impl Own {
    /// Started for `model`, with as many requests side by side as fit
    /// wholly on the graphics card now (Ollama is asked, with the model
    /// loaded: a server that had to leave part of it in the computer's
    /// memory is started again with one fewer). Gives the client and that
    /// number.
    pub fn start(model: &str) -> Result<(Ollama, Own, usize), String> {
        let mut n = MOST_SIDE_BY_SIDE;
        loop {
            let (ollama, own) = Self::serve(model, n)?;
            if !ollama.models()?.iter().any(|m| m == model || m.strip_suffix(":latest") == Some(model)) {
                return Err(format!("its own server does not see the model {model}"));
            }
            if n == 1 || ollama.load()? {
                return Ok((ollama, own, n as usize));
            }
            n -= 1;
        }
    }

    fn serve(model: &str, parallel: u64) -> Result<(Ollama, Own), String> {
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
        let mut cmd = serve_command();
        cmd.env("OLLAMA_HOST", format!("127.0.0.1:{port}"))
            .env("OLLAMA_NUM_PARALLEL", parallel.to_string())
            .env("OLLAMA_MAX_LOADED_MODELS", "1")
            .env("OLLAMA_FLASH_ATTENTION", "1")
            .env("OLLAMA_KV_CACHE_TYPE", "q8_0");
        let child = cmd.spawn().map_err(|e| format!("Ollama could not be started: {e}"))?;
        let own = Own::adopt(child);
        let ollama = Ollama::new(&format!("http://127.0.0.1:{port}"), model)?;
        if !ollama.wait_up(Duration::from_secs(30)) {
            return Err("Ollama was started but did not answer in 30 seconds".into());
        }
        Ok((ollama, own))
    }

    #[cfg(windows)]
    fn adopt(child: std::process::Child) -> Own {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject};
        // SAFETY: a new unnamed job object; the limit structure is a plain
        // C struct, zeroed and then given the one flag; the process handle
        // is the child's own, alive while `child` is.
        let job = unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !job.is_null() {
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
                AssignProcessToJobObject(job, child.as_raw_handle());
            }
            job
        };
        Own { child, job }
    }

    #[cfg(not(windows))]
    fn adopt(child: std::process::Child) -> Own {
        Own { child }
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(windows)]
        if !self.job.is_null() {
            // SAFETY: the job handle made in `adopt`, closed once; closing
            // it ends whatever the server started (the model runner)
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.job);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_with_no_room_for_its_answer_is_not_sent() {
        // nothing listens there: an error from the length check alone
        let o = Ollama::new("http://127.0.0.1:9", "none").unwrap();
        let e = o.ask("", &"海".repeat(8000), &json!({}), 500).unwrap_err();
        assert!(broken(&e), "{e}");
    }

    #[test]
    fn a_model_repeating_itself_is_a_fault_in_the_answer_not_in_ollama() {
        assert!(looped("Ollama: prediction aborted, token repeat limit reached"));
        assert!(!looped("Ollama: model 'x' not found"));
        assert!(!looped("Ollama: error sending request: connection refused"));
    }
}
