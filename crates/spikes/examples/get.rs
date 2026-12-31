//! Fetch one address, and print the status, then the body. Copy this to start a spike.

use std::error::Error;

use tracker::config::Config;

fn main() -> Result<(), Box<dyn Error>> {
    let url = std::env::args().nth(1).ok_or("usage: get <url>")?;
    let response = spikes::get(&Config::from_env(), &url)?;
    eprintln!("HTTP {}", response.status);
    println!("{}", response.body);
    Ok(())
}
