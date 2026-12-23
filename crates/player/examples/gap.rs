//! How long songs take to start: `gap <output id or -> <catalogue id>...`. Plays the first cold,
//! then each of the others after it was prepared, at a low volume.

use farfromthetree_player::engine::{EngineLink, ProcessEngine};
use farfromthetree_protocol::{Command, Event};
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [output, songs @ ..] = &args[..] else { anyhow::bail!("gap <output id or -> <catalogue id>...") };
    let mut engine = ProcessEngine::new()?;
    engine.send(Command::SetVolume { volume: 0.05 })?;
    engine.send(Command::SetOutput { device: (output != "-").then(|| output.clone()) })?;
    for (i, id) in songs.iter().enumerate() {
        let began = Instant::now();
        engine.send(Command::Play { catalog_id: id.clone(), position: None })?;
        let (mut playing, mut moving) = (None, None);
        while moving.is_none() && began.elapsed() < Duration::from_secs(20) {
            match engine.try_recv() {
                Some(Event::Playing { catalog_id, .. }) if catalog_id == *id => playing = Some(began.elapsed()),
                Some(Event::Position { catalog_id, position, .. }) if catalog_id == *id && position > 0.0 => {
                    moving = Some(began.elapsed().saturating_sub(Duration::from_secs_f64(position)));
                }
                Some(Event::Error { message, .. }) => println!("error: {message}"),
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        println!("{} {id}: playing after {playing:?}, sound from {moving:?}", if i == 0 { "cold" } else { "next" });
        if let Some(next) = songs.get(i + 1) {
            engine.send(Command::Prefetch { catalog_ids: vec![next.clone()] })?;
            std::thread::sleep(Duration::from_secs(4));
        }
    }
    engine.send(Command::Shutdown)?;
    Ok(())
}
