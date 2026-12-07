//! The server helper and the commands that run it.

pub const HELPER: &str = include_str!("helper.sh");

/// Random lowercase hex of `n` bytes.
pub fn rand_hex(n: usize) -> String {
    use std::io::Read;
    let mut b = vec![0u8; n];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let seed = t.as_nanos() as u64 ^ (std::process::id() as u64) << 32;
        for (i, x) in b.iter_mut().enumerate() {
            *x = (seed.rotate_left(i as u32 * 8) & 0xff) as u8;
        }
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// FNV-1a: content address for the cached helper (not a security boundary; the
/// cache lives in the user's own home directory).
fn helper_hash() -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in HELPER.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Where the helper is cached on the server.
pub fn helper_path() -> String {
    format!("~/.cache/tssh/helper-{}.sh", helper_hash())
}

/// Remote command running `helper.sh ARGS`. Without `bootstrap` it runs the cached
/// helper directly, exiting 127 if it's gone (not `sh FILE`'s own code for a missing
/// file: bash says 127, dash 2). With `bootstrap`, a missing helper is first
/// received on stdin: the command prints `TSSH-UPLOAD <nonce>` and reads lines up
/// to `TSSH-EOF` (see [`upload_payload`]). Every login shell (sh, bash, zsh, fish,
/// csh) must parse these: no `!`, no `$(...)`, single quotes only.
pub fn command(args: &str, nonce: &str, bootstrap: bool) -> String {
    let path = helper_path();
    if !bootstrap {
        return format!("exec sh -c '[ -f \"$0\" ] || exit 127; exec sh \"$0\" \"$@\"' {path} {args}");
    }
    let file = path.trim_start_matches("~/");
    format!(
        "exec sh -c 'D=$HOME/.cache/tssh; P=$HOME/{file}; \
if [ ! -f \"$P\" ]; then mkdir -p \"$D\" && chmod 700 \"$D\" || exit 3; stty -echo 2>/dev/null; \
echo TSSH-UPLOAD {nonce}; T=\"$P.$$\"; : > \"$T\" || exit 3; \
while IFS= read -r l && [ \"$l\" != TSSH-EOF ]; do printf \"%s\\n\" \"$l\" >> \"$T\"; done; \
mv -f \"$T\" \"$P\" || exit 3; fi; exec sh \"$P\" \"$@\"' tssh {args}"
    )
}

/// What to send after `TSSH-UPLOAD`.
pub fn upload_payload() -> String {
    let mut payload = String::with_capacity(HELPER.len() + 16);
    for line in HELPER.lines() {
        payload.push_str(line);
        payload.push('\n');
    }
    payload.push_str("TSSH-EOF\n");
    payload
}

/// Base ssh options for every connection: never ride a ControlMaster, which may be
/// dead. ssh uses the first value it sees for an option, so these can't be overridden.
pub fn base_ssh_opts() -> Vec<String> {
    ["-o", "ControlMaster=no", "-o", "ControlPath=none"].iter().map(|s| s.to_string()).collect()
}
