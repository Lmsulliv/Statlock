//! Stopping a long command from outside.

use tokio::signal::unix::{SignalKind, signal};

/// End the process with `exit_code` on Ctrl-C or SIGTERM (what `docker stop` sends).
///
/// Without this a container would ignore both: Linux gives process 1 no default action
/// for a signal. Exiting at any moment is safe, because one match is one transaction
/// and SQLite discards an unfinished one when the file is next opened.
pub fn exit_on_signal(exit_code: i32) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    // Registered before returning, so no signal that comes later is missed.
    let (mut interrupt, mut terminate) = {
        let _inside_runtime = runtime.enter();
        (signal(SignalKind::interrupt())?, signal(SignalKind::terminate())?)
    };
    std::thread::spawn(move || {
        runtime.block_on(async {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
        });
        tracing::info!("stopped by a signal");
        std::process::exit(exit_code);
    });
    Ok(())
}
