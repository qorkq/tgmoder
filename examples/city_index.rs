//! Convert the GeoNames cities15000 text stream into a compact, sorted
//! name-to-zone index. See data/README.md for the source and licence.
#[path = "../src/city_key.rs"]
mod city_key;
use city_key::normalized;
use flate2::{Compression, write::GzEncoder};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Write};

fn main() -> anyhow::Result<()> {
    let mut cities: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut count = 0;
    for raw in io::stdin().lock().lines() {
        let line = raw?;
        let f: Vec<_> = line.split('\t').collect();
        anyhow::ensure!(f.len() == 19, "Expected the 19 GeoNames columns.");
        let zone = f[17];
        if zone.is_empty() || jiff::tz::TimeZone::get(zone).is_err() {
            continue;
        }
        count += 1;
        // The first two columns are the local and ASCII names. Keep the
        // Cyrillic alternates too. Discard codes, IDs, populations and positions.
        for label in [f[1], f[2]].into_iter().chain(
            f[3].split(',')
                .filter(|s| s.chars().any(|c| ('\u{400}'..='\u{52F}').contains(&c))),
        ) {
            let name = normalized(label);
            if name.chars().count() < 2
                || name.len() > 180
                || !name.chars().any(char::is_alphabetic)
            {
                continue;
            }
            cities.entry(name).or_default().insert(zone.into());
        }
    }
    anyhow::ensure!(count > 20000, "Incomplete source data.");
    let mut zip = GzEncoder::new(io::stdout().lock(), Compression::best());
    eprintln!("{count} localities, {} name keys", cities.len());
    for (name, zones) in cities {
        writeln!(
            zip,
            "{name}\t{}",
            zones.into_iter().collect::<Vec<_>>().join(" ")
        )?;
    }
    zip.finish()?.flush()?;
    Ok(())
}
