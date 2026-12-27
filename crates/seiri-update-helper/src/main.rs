//! Entrypoint for `seiri-update-helper.exe` (`M5-T07`).

fn main() {
    let job = match seiri_update_helper::parse_args(std::env::args()) {
        Ok(job) => job,
        Err(err) => {
            eprintln!("seiri-update-helper error: {err}");
            std::process::exit(1);
        }
    };
    let code = seiri_update_helper::run_job(&job);
    if code != 0 {
        std::process::exit(code);
    }
}
