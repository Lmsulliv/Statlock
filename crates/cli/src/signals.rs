//! Stopping a long command from outside.

use std::io;

/// End the process with `exit_code` on Ctrl-C or SIGTERM (what `docker stop` sends).
///
/// Without this a container would ignore both: Linux gives process 1 no default action
/// for a signal. Exiting at any moment is safe, because one match is one transaction
/// and SQLite discards an unfinished one when the file is next opened.
pub fn exit_on_signal(exit_code: i32) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let stopped = {
        let _inside_runtime = runtime.enter();
        stop_signal()?
    };
    std::thread::spawn(move || {
        runtime.block_on(stopped);
        tracing::info!("stopped by a signal");
        std::process::exit(exit_code);
    });
    Ok(())
}

/// Finishes when the process is asked to stop. The handlers are in place as soon as
/// this returns, so no later signal is missed.
#[cfg(unix)]
fn stop_signal() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

#[cfg(not(unix))]
fn stop_signal() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    Ok(async {
        // An error means Ctrl-C can't be watched; its default action still ends us.
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    })
}
