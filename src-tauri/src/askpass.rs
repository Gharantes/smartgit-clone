//! Password prompts: git and ssh run this app's binary as their askpass helper, and the helper
//! relays each prompt to the running app over a loopback socket.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};

/// Holds "<port> <token>"; set, it starts the binary as the helper.
pub const VAR: &str = "SMARTGIT_CLONE_ASKPASS";

static ENV: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();
static PENDING: Mutex<Vec<(u64, Sender<Option<String>>)>> = Mutex::new(Vec::new());

/// Variables that make git and ssh ask through the app; empty until `listen` ran.
pub fn env() -> &'static [(&'static str, String)] {
    ENV.get().map_or(&[], |v| v)
}

/// Listens for the helper on a loopback port; `ask(id, prompt)` must lead to `answer(id, ..)`.
pub fn listen(ask: impl Fn(u64, String) + Send + Sync + 'static) -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let exe = std::env::current_exe()?.to_string_lossy().into_owned();
    let value = format!("{} {token}", listener.local_addr()?.port());
    let _ = ENV.set(vec![
        (VAR, value),
        ("GIT_ASKPASS", exe.clone()),
        ("SSH_ASKPASS", exe),
        ("SSH_ASKPASS_REQUIRE", "force".into()),
    ]);
    serve(listener, token, ask);
    Ok(())
}

/// Answers each helper connection on its own thread.
fn serve(listener: TcpListener, token: String, ask: impl Fn(u64, String) + Send + Sync + 'static) {
    let (token, ask) = (Arc::new(token), Arc::new(ask));
    std::thread::spawn(move || {
        for (id, stream) in (1..).zip(listener.incoming()) {
            let (Ok(stream), token, ask) = (stream, token.clone(), ask.clone()) else { continue };
            std::thread::spawn(move || handle(stream, &token, id, &*ask));
        }
    });
}

/// Reads "<token>\n<prompt>", waits for the user, then replies "ok\n<answer>" or "cancel".
fn handle(stream: TcpStream, token: &str, id: u64, ask: &dyn Fn(u64, String)) -> std::io::Result<()> {
    let mut text = String::new();
    (&stream).take(64 * 1024).read_to_string(&mut text)?;
    let Some((got, prompt)) = text.split_once('\n') else { return Ok(()) };
    if got != token {
        return Ok(());
    }
    let (tx, rx) = channel();
    PENDING.lock().unwrap().push((id, tx));
    ask(id, prompt.to_owned());
    let reply = match rx.recv() {
        Ok(Some(answer)) => format!("ok\n{answer}"),
        _ => "cancel".into(),
    };
    (&stream).write_all(reply.as_bytes())
}

/// Hands the user's answer (None if cancelled) to the helper waiting on prompt `id`.
pub fn answer(id: u64, text: Option<String>) {
    let mut pending = PENDING.lock().unwrap();
    if let Some(i) = pending.iter().position(|(p, _)| *p == id) {
        let _ = pending.swap_remove(i).1.send(text);
    }
}

/// Helper side: sends `prompt` to the app named by `value` and returns the answer; Err if cancelled.
pub fn relay(value: &str, prompt: &str) -> Result<String, ()> {
    let (port, token) = value.split_once(' ').ok_or(())?;
    let mut stream = TcpStream::connect(("127.0.0.1", port.parse::<u16>().map_err(drop)?)).map_err(drop)?;
    write!(stream, "{token}\n{prompt}").map_err(drop)?;
    stream.shutdown(Shutdown::Write).map_err(drop)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(drop)?;
    reply.strip_prefix("ok\n").map(str::to_owned).ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_gets_the_answer_and_fails_on_cancel_or_wrong_token() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        serve(listener, "tok".into(), move |id, prompt: String| {
            log.lock().unwrap().push(prompt.clone());
            answer(id, (!prompt.starts_with("Cancel")).then(|| format!("secret for {prompt}")));
        });

        let ok = relay(&format!("{port} tok"), "Password for 'https://h': ");
        let cancelled = relay(&format!("{port} tok"), "Cancel me");
        let wrong = relay(&format!("{port} bad"), "Password?");

        assert_eq!(ok, Ok("secret for Password for 'https://h': ".into()));
        assert_eq!(cancelled, Err(()));
        assert_eq!(wrong, Err(()));
        assert_eq!(*asked.lock().unwrap(), ["Password for 'https://h': ", "Cancel me"]);
    }
}
