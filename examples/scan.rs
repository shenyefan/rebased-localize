//! Read-only diagnostic: cargo run --no-default-features --example scan -- [IDE directory]
use rebased_localize::{Cancel, discovery};
fn main() -> anyhow::Result<()> {
    let mut roots = discovery::roots();
    roots.extend(std::env::args_os().skip(1).map(std::path::PathBuf::from));
    let result = discovery::scan(&roots, &Cancel::default(), |p| {
        println!(
            "{} | {} | {} | {}",
            p.ide_name, p.descriptor.locale, p.descriptor.version, p.build
        )
    })?;
    println!(
        "{} language packs; target build: {}",
        result.plugins.len(),
        result.target_build
    );
    for notice in result.notices {
        eprintln!("{notice}");
    }
    Ok(())
}
