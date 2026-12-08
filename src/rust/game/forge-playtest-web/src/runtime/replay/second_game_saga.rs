//! Bind the independent title's Gherkin to the shared engine, cooker and archive reader.
#[allow(
    dead_code,
    reason = "other cooker suites use the failure scripts and cleanup probes"
)]
#[path = "../../../../forge-asset-pipeline/tests/support/cook_memory.rs"]
mod cook_memory;
mod cooker;
mod title;

use super::super::asset::{Assets, VerifiedManifest};
use super::super::level::Loader;
use super::super::{AssetSlotId, PlaytestGame};
use super::{ArchivePort, Import, Timeline};
use crate::replay::Session;
use cooker::Cooked;
use forge_asset_pipeline::sha256_hex;
use forge_game_engine::{FixedClock, GameSimulation};
use forge_scene::bdd::{ensure, verify, Steps};
use sha2::Digest;
use title::{Game, Observation, CLIP, LEVEL, TITLE};

const FEATURE: &str =
    include_str!("../../../../../authoring/forge-scene/features/saga_second_game_replay.feature");
const GAME_LOCK: &str = include_str!("../../../../Cargo.lock");

#[derive(Default)]
struct World {
    cooked: Option<Cooked>,
    live: Vec<Observation>,
    replay: Vec<Observation>,
    entities: Vec<String>,
    journal: Vec<u8>,
    archived: Vec<String>,
    renders_before_replay: usize,
}

impl World {
    fn setup(&mut self) {
        self.cooked = Some(Cooked::cook());
    }

    fn record(&mut self) {
        let cooked = self.cooked.as_ref().unwrap();
        let manifest = VerifiedManifest::decode(&cooked.files["manifest"], Game::ASSETS).unwrap();
        let level = &cooked.files[LEVEL];
        assert!(manifest.contains(AssetSlotId(1), level));
        let (_, level, _) = Game::decode_level(level).unwrap();
        let mut game = Game::from_level(level, 2, 0);
        let mut journal = Session::new(1);
        journal.activate(1, 2, 1, Some(manifest.words()));
        let mut clock = FixedClock::default();
        self.live.push(game.observation());
        // Distribute exactly two seconds across 120 integer-microsecond frames.
        for elapsed in [16_667, 16_667, 16_666].into_iter().cycle().take(120) {
            let budget = clock.advance(elapsed);
            assert_eq!((budget.ticks, budget.dropped), (1, 0));
            assert!(game.replay_tick(true));
            journal.record(game.tick(), true);
            self.live.push(game.observation());
        }
        assert_eq!(clock.interpolation(), 0);
        self.journal = serde_json::to_vec(&journal).unwrap();
    }

    fn play(&mut self) {
        let cooked = self.cooked.as_ref().unwrap();
        self.renders_before_replay = cooked.raster.calls();
        let mut import = Import::<Game>::parse(&self.journal, &Loader::new()).unwrap();
        let mut archive = ArchivePort::new();
        let mut assets = Assets::new(Game::ASSETS, Game::CLIPS);
        let digest = sha2::Sha256::digest(&cooked.files["manifest"]);
        // Only the FGR1 read record identifies the archive object to be supplied.
        while archive.read(&import) != 0 {
            let request = &archive.wire;
            assert_eq!(&request[..4], b"FGR1");
            let generation = u32::from_le_bytes(request[4..8].try_into().unwrap());
            let slot = u32::from_le_bytes(request[8..12].try_into().unwrap());
            assert_eq!(&request[12..], &digest[..]);
            let asset = AssetSlotId::from_wire(slot, Game::ASSETS).unwrap();
            let id = Game::ASSETS[usize::from(asset.0)].name;
            let bytes = &cooked.files[id];
            assets
                .reserve_bytes(asset, bytes.len())
                .unwrap()
                .copy_from_slice(bytes);
            assert!(archive.accept(generation, &mut import, &mut assets));
            self.archived.push(id.to_owned());
        }
        assert_eq!(self.archived, ["manifest", LEVEL]);
        let mut timeline = Timeline::new();
        assert!(timeline.step(&import).unwrap()); // activate the digest-verified cooked level
        self.replay.push(timeline.room.observation());
        while timeline.step(&import).unwrap() {
            self.replay.push(timeline.room.observation());
        }
        assert!(timeline.done(&import));
        self.entities = timeline.room.entities();
    }
}

fn fixed_clock(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the shared game engine can step a minimal test game at a fixed 60 Hz tick",
            |w, _| {
                w.setup();
                Ok(())
            },
        )
        .given(
            "the test game may define its own entities and clip lengths apart from Scout",
            |w, _| {
                ensure(
                    Game::decode_level(&w.cooked.as_ref().unwrap().files[LEVEL]).is_some(),
                    "own authored level did not load",
                )
            },
        )
        .when(
            "the test game runs for 120 consecutive ticks with held movement input",
            |w, _| {
                w.record();
                Ok(())
            },
        )
        .then(
            "the engine reports exactly 120 completed ticks for the run",
            |w, _| ensure(w.live.last().unwrap().tick == 120, "live clock"),
        )
        .then(
            "the test entity stands at the deterministic position for tick 120",
            |w, _| {
                ensure(
                    w.live.last().unwrap().position == 367,
                    "expected 7 + 120 * 3",
                )
            },
        )
        .then(
            "the active clip shows the frame expected at tick 120",
            |w, _| {
                ensure(
                    w.live.last().unwrap().frame == 1,
                    "2000 ms modulo 160 ms places the clip in its second frame",
                )
            },
        )
}

fn published_assets(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the asset cooker can cook the test game into a manifest keyed by string IDs",
            |_, _| Ok(()),
        )
        .given(
            "each cooked entry may carry the test entity and clip identifiers as strings",
            |_, _| Ok(()),
        )
        .when(
            "cooking completes for the unchanged test game sources",
            |w, _| {
                w.setup();
                Ok(())
            },
        )
        .then(
            "the published manifest lists each asset under its string identifier",
            |w, _| {
                let entries = w.cooked.as_ref().unwrap().manifest["entries"]
                    .as_object()
                    .unwrap();
                ensure(
                    entries
                        .keys()
                        .map(String::as_str)
                        .eq(["lumen-atlas", "lumen-image", LEVEL]),
                    "published title keys",
                )
            },
        )
        .then(
            "every listed identifier resolves to cooked bytes in the manifest",
            |w, _| {
                let cooked = w.cooked.as_ref().unwrap();
                for (name, entry) in cooked.manifest["entries"].as_object().unwrap() {
                    ensure(
                        entry["sha256"].as_str() == Some(&sha256_hex(&cooked.files[name])),
                        "cooked asset digest",
                    )?;
                }
                Ok(())
            },
        )
        .then(
            "no Scout identifier appears in the published manifest",
            |w, _| {
                ensure(
                    !w.cooked
                        .as_ref()
                        .unwrap()
                        .manifest
                        .to_string()
                        .contains("scout"),
                    "unexpected Scout reference",
                )
            },
        )
}

fn archived_replay(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the test game can record a bounded session in FGR1 form while it ticks",
            |w, _| {
                w.setup();
                w.record();
                Ok(())
            },
        )
        .given(
            "the replay reader can step a recorded FGR1 session on the shared engine",
            |w, _| {
                ensure(
                    Import::<Game>::parse(&w.journal, &Loader::new()).is_some(),
                    "shared reader rejected journal",
                )
            },
        )
        .when(
            "the recorded 120-tick session replays from its first tick",
            |w, _| {
                w.play();
                Ok(())
            },
        )
        .then(
            "replay finishes at exactly tick 120 with the recorded final position",
            |w, _| {
                let end = w.replay.last().unwrap();
                ensure(
                    end.tick == 120
                        && end.position == 367
                        && end.position == w.live.last().unwrap().position,
                    "unexpected replay endpoint",
                )
            },
        )
        .then(
            "the replayed clip frame matches the recorded frame at every checked tick",
            |w, _| {
                ensure(
                    w.live.len() == 121 && w.replay == w.live,
                    "observations differ for ticks 0..=120",
                )
            },
        )
        .then(
            "the replay outcome matches the live outcome without new cooked assets",
            |w, _| {
                let cooked = w.cooked.as_ref().unwrap();
                ensure(
                    w.live.last().unwrap().finished
                        && w.replay.last().unwrap().finished
                        && cooked.raster.calls() == w.renders_before_replay,
                    "expected goal with original generation",
                )
            },
        )
}

fn independent_title(steps: Steps<World>) -> Steps<World> {
    steps
        .given("the shared engine in game/ can run a game from cooked bytes and tick inputs alone",
               |w, _| { w.setup(); Ok(()) })
        .given("the test harness may list every crate the running game depends on",
               |_, _| ensure(GAME_LOCK.contains("[[package]]"), "missing game workspace lock"))
        .when("the test game boots and completes its replay using only engine doubles",
              |w,_| { w.record(); w.play(); Ok(()) })
        .then("the dependency list holds the shared engine and test doubles with no forge-game-scout entry", |w, _| {
            let packages:Vec<_> = GAME_LOCK.lines().filter_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"')).collect();
            ensure(packages.contains(&"forge-game-engine") && packages.contains(&"forge-asset-pipeline") &&
                   !packages.contains(&"forge-game-scout"), "unexpected game workspace dependencies")?;
            ensure(w.cooked.as_ref().unwrap().raster.calls() == 2, "expected two memory raster calls")
        })
        .then("the running game shows only test entities with no Scout entity present",
              |w,_| ensure(w.entities == [TITLE], "unexpected replay entities"))
        .then("the completed replay holds no Scout clip identifier in its manifest", |w, _| {
            let cooked = w.cooked.as_ref().unwrap();
            let atlas:serde_json::Value=serde_json::from_slice(&cooked.files["lumen-atlas"]).unwrap();
            ensure(w.archived == ["manifest",LEVEL] && atlas["clips"].as_object().unwrap().keys().map(String::as_str).eq([CLIP]),
                   "wrong archived manifest or animation catalog")
        })
}

#[test]
fn second_game_saga() {
    let steps = fixed_clock(Steps::new());
    let steps = published_assets(steps);
    let steps = archived_replay(steps);
    let steps = independent_title(steps);
    assert_eq!(verify(FEATURE, &steps).unwrap().scenarios, 4);
}
