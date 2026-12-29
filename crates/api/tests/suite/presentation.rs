//! The presentation-spec acceptance scenarios on the shared seeded world.

mod improvement_digest {
    use std::collections::BTreeSet;

    use api::scope::Scope;
    use api::service::heroes::played_heroes;
    use api::service::improvement::{Digest, DigestEntry, improvement, improvement_with_summary};
    use api::service::matchups::matchups;
    use rusqlite::params;
    use serde_json::json as j;
    use stats::Verdict;

    use crate::world::{E_WATCH, E_WEAK, HERO_BRAWL, HERO_ME, JUNE, SNAPSHOT, SeedMatch, World, add_match, json};

    /// An enemy only the second hero meets.
    const OTHER_ENEMY: i64 = 40;

    fn min_games(min_games: i64) -> Scope {
        Scope { min_games, ..Scope::default() }
    }

    fn digest(world: &World, min: i64, hero_id: Option<i64>) -> Digest {
        improvement(&world.ctx(), &min_games(min), hero_id).unwrap()
    }

    fn enemies<'a>(entries: impl IntoIterator<Item = &'a DigestEntry>) -> BTreeSet<i64> {
        let enemy = |entry: &DigestEntry| match entry {
            DigestEntry::Matchup(entry) => Some(entry.row.enemy_hero_id),
            DigestEntry::Item(_) => None,
        };
        entries.into_iter().filter_map(enemy).collect()
    }

    fn all_entries(digest: &Digest) -> impl Iterator<Item = &DigestEntry> {
        let lists = &digest.lists;
        lists.confirmed_weaknesses.iter().chain(&lists.confirmed_strengths).chain(&lists.watch_list)
    }

    fn item_heroes(digest: &Digest) -> BTreeSet<i64> {
        let hero = |entry: &DigestEntry| match entry {
            DigestEntry::Item(entry) => Some(entry.hero_id),
            DigestEntry::Matchup(_) => None,
        };
        all_entries(digest).filter_map(hero).collect()
    }

    /// Scenario 5.
    #[test]
    fn an_unconfirmed_delta_never_leaves_the_watch_list() {
        let lists = digest(&World::seeded(), 3, None).lists;
        let verdicts = |entries: &[DigestEntry]| entries.iter().map(|e| e.stats().verdict).collect::<Vec<_>>();
        assert!(verdicts(&lists.confirmed_weaknesses).iter().all(|v| *v == Verdict::ClearWeakness));
        assert!(verdicts(&lists.confirmed_strengths).iter().all(|v| *v == Verdict::ClearStrength));
        assert!(verdicts(&lists.watch_list).iter().all(|v| v.is_leaning()));

        assert!(enemies(&lists.confirmed_weaknesses).contains(&E_WEAK));
        assert!(enemies(&lists.watch_list).contains(&E_WATCH)); // a large gap, but unconfirmed
        assert!(!enemies(&lists.confirmed_weaknesses).contains(&E_WATCH));
        assert!(!enemies(&lists.confirmed_strengths).contains(&E_WATCH));
    }

    #[test]
    fn min_games_gates_the_digest_but_not_the_table() {
        // The confirmed weakness rests on 30 games.
        let world = World::seeded();
        let table = matchups(&world.ctx(), &min_games(31), None).unwrap();
        assert!(table.iter().any(|row| row.enemy_hero_id == E_WEAK));
        assert!(!enemies(all_entries(&digest(&world, 31, None))).contains(&E_WEAK));
        assert!(enemies(&digest(&world, 3, None).lists.confirmed_weaknesses).contains(&E_WEAK));
    }

    /// A second hero in Normal games, with a confirmed weakness of its own and no items.
    fn add_second_hero(world: &World) {
        world.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, 'Seven', ?)", params![OTHER_ENEMY, JUNE]);
        for i in 0..30 {
            let vs = SeedMatch { my_hero: HERO_BRAWL, enemy: OTHER_ENEMY, ..Default::default() };
            add_match(&world.db, SeedMatch { match_id: 6000 + i, won: i < 6, ..vs }).unwrap();
        }
        world.exec(
            "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                                                wins, matches, fetched_at)
             VALUES (?, ?, ?, 0, 0, 116, 250, 500, ?)",
            params![SNAPSHOT, HERO_BRAWL, OTHER_ENEMY, JUNE],
        );
    }

    #[test]
    fn the_digest_narrows_to_the_selected_hero() {
        let world = World::seeded();
        add_second_hero(&world);

        let mine = digest(&world, 3, Some(HERO_ME));
        assert!(enemies(all_entries(&mine)).contains(&E_WEAK));
        assert!(!enemies(all_entries(&mine)).contains(&OTHER_ENEMY));
        assert_eq!(item_heroes(&mine), BTreeSet::from([HERO_ME]));

        let other = digest(&world, 3, Some(HERO_BRAWL));
        assert!(enemies(all_entries(&other)).contains(&OTHER_ENEMY));
        assert!(!enemies(all_entries(&other)).contains(&E_WEAK));
        assert_eq!(item_heroes(&other), BTreeSet::new());

        let both = digest(&world, 3, None);
        assert!(enemies(all_entries(&both)).is_superset(&BTreeSet::from([E_WEAK, OTHER_ENEMY])));
        assert!(item_heroes(&both).contains(&HERO_ME));
    }

    /// Scenario 6, for this screen.
    #[test]
    fn an_empty_database_gives_an_empty_digest() {
        let world = World::empty();
        let nothing = j!({"entries": [], "confirmed": 0, "leaning": 0});
        let expected = j!({
            "confirmed_weaknesses": [],
            "confirmed_strengths": [],
            "watch_list": [],
            "win_conditions": [],
            "habits": [],
            "summary": {"work_on": nothing, "strengths": nothing},
            "across_heroes": null,
        });
        assert_eq!(json(improvement_with_summary(&world.ctx(), &Scope::default(), None).unwrap()), expected);
        assert_eq!(played_heroes(&world.ctx(), &Scope::default()).unwrap(), []);
    }

    #[test]
    fn played_heroes_are_those_of_the_game_mode_by_name() {
        let world = World::seeded();
        let heroes = |scope: &Scope| json(played_heroes(&world.ctx(), scope).unwrap());
        let wraith = j!({"hero_id": HERO_ME, "name": "Wraith", "image_url": null});
        let abrams = j!({"hero_id": HERO_BRAWL, "name": "Abrams", "image_url": null});
        assert_eq!(heroes(&Scope::default()), j!([wraith]));
        assert_eq!(heroes(&Scope { game_mode: "4".into(), ..Scope::default() }), j!([abrams]));

        add_second_hero(&world);
        assert_eq!(heroes(&Scope::default()), j!([abrams, wraith]));
    }
}
