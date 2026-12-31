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
            "comparisons": {"total": 0, "watch_by_chance": 0},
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

mod matchups_and_items {
    use std::collections::BTreeSet;

    use rusqlite::params;
    use serde_json::json;

    use crate::world::{
        E_BRACKET, E_BRAWL, E_ERA, E_TWO, E_WATCH, E_WEAK, ERA2, HERO_ME, IT_WATCH, IT_WEAK, JUNE, SNAPSHOT, World,
        json as to_json,
    };
    use api::queries::items::baseline_item_stats;
    use api::queries::matchups::{WinCount, baseline_matchups};
    use api::queries::stored::StoredEras;
    use api::scope::Scope;
    use api::service::items::items;
    use api::service::matchups::{MatchupRow, matchups};
    use api::service::overview::rebin_eras;
    use api::service::ranks::ranks;
    use stats::Verdict;
    use stats::mix::Cell;

    fn matchup_rows(world: &World, scope: &Scope) -> Vec<MatchupRow> {
        matchups(&world.ctx(), scope, None).unwrap()
    }

    fn against(world: &World, scope: &Scope, enemy: i64) -> MatchupRow {
        matchup_rows(world, scope).into_iter().find(|row| row.enemy_hero_id == enemy).expect("a row for the enemy")
    }

    fn at_badges(badge_min: i64, badge_max: i64) -> Scope {
        Scope { badge_min, badge_max, ..Default::default() }
    }

    fn in_eras(era_ids: &[i64]) -> Scope {
        Scope { era_ids: Some(era_ids.to_vec()), ..Default::default() }
    }

    /// Scenario 1. Two wins out of two, and the row still shows: `min_games` hides nothing.
    #[test]
    fn a_two_game_matchup_shows_without_a_verdict() {
        let world = World::seeded();
        for min_games in [1, 5] {
            let haze = against(&world, &Scope { min_games, ..Default::default() }, E_TWO);
            assert_eq!((haze.games, haze.wins), (2, 2));
            assert_eq!(haze.stats.verdict, Verdict::NotEnoughData);
        }
    }

    /// Scenario 2: the rank slider moves the personal and the baseline side together.
    #[test]
    fn a_rank_range_changes_personal_games_and_sums_the_baseline_again() {
        let world = World::seeded();
        let full = against(&world, &Scope::default(), E_BRACKET);
        let narrow = against(&world, &at_badges(31, 60), E_BRACKET);
        assert_eq!((full.games, full.stats.global_matches), (8, 300)); // all three brackets
        assert_eq!((narrow.games, narrow.stats.global_matches), (4, 100)); // only 31-60
    }

    /// Scenario 3: moving an era boundary needs one UPDATE and no new ingestion.
    #[test]
    fn redrawing_an_era_moves_its_games() {
        let world = World::seeded();
        assert_eq!(against(&world, &in_eras(&[ERA2]), E_ERA).games, 2); // the June ones

        world.exec("UPDATE patch_eras SET started_at = '2026-05-01T00:00:00+00:00' WHERE era_id = ?", [ERA2]);
        rebin_eras(&world.ctx()).unwrap();
        assert_eq!(against(&world, &in_eras(&[ERA2]), E_ERA).games, 4); // and now the May ones
    }

    /// Scenario 4: a bookmarked scope shows the same thing every time, cached or not.
    #[test]
    fn a_bookmarked_scope_is_deterministic() {
        let (one, two) = (World::seeded(), World::seeded());
        let scope = Scope { era_ids: Some(vec![ERA2]), min_games: 1, ..at_badges(31, 60) }.snapped();
        let text = |world: &World| serde_json::to_string(&matchup_rows(world, &scope)).unwrap();
        let first = text(&one);
        assert!(first.len() > 2);
        assert_eq!(text(&one), first);
        assert_eq!(text(&two), first);
    }

    /// Scenario 6.
    #[test]
    fn an_empty_database_gives_empty_lists() {
        let world = World::empty();
        assert_eq!(matchup_rows(&world, &Scope::default()), []);
        assert_eq!(items(&world.ctx(), &Scope::default(), HERO_ME).unwrap(), []);
    }

    /// Scenario 7.
    #[test]
    fn street_brawl_never_mixes_with_normal() {
        let world = World::seeded();
        let enemies = |mode: &str| -> BTreeSet<i64> {
            let scope = Scope { game_mode: mode.into(), ..Default::default() };
            matchup_rows(&world, &scope).iter().map(|row| row.enemy_hero_id).collect()
        };
        assert_eq!(enemies("1"), BTreeSet::from([E_TWO, E_BRACKET, E_ERA, E_WEAK, E_WATCH]));
        assert_eq!(enemies("4"), BTreeSet::from([E_BRAWL]));
    }

    #[test]
    fn matchups_are_in_name_order() {
        let world = World::seeded();
        let rows = matchup_rows(&world, &Scope::default());
        let names: Vec<&str> = rows.iter().map(|row| row.enemy_hero_name.as_str()).collect();
        assert_eq!(names, ["Bebop", "Haze", "Lash", "McGinnis", "Vindicta"]);
    }

    /// The whole row, so a renamed or missing key shows up. 6 wins in 30 against an even
    /// baseline of 500 games is a confirmed weakness.
    #[test]
    fn a_matchup_row_has_every_key_of_the_contract() {
        let row = to_json(against(&World::seeded(), &Scope::default(), E_WEAK));
        assert_eq!(
            row,
            json!({
                "enemy_hero_id": E_WEAK, "enemy_hero_name": "Lash", "enemy_hero_image_url": null,
                "games": 30, "wins": 6, "left_out_games": 0, "kills_by_them_on_you": 0, "kills_by_you_on_them": 0,
                "winrate": 0.2, "ci_low": 0.095, "ci_high": 0.3731,
                "global_matches": 500, "global_rate": 0.5, "adjusted_rate": 0.275,
                "delta": -0.225, "raw_delta": -0.3, "verdict": "clear_weakness", "verdict_reason": null,
            })
        );
    }

    /// Clear calls first, each with its timing against the baseline's. The item changes nothing
    /// for the field, so what I'm expected to win with it is my own 16 of 49 on the hero.
    #[test]
    fn item_rows_have_every_key_of_the_contract() {
        let world = World::seeded();
        let rows = to_json(items(&world.ctx(), &Scope::default(), HERO_ME).unwrap());
        assert_eq!(rows.as_array().unwrap().len(), 2);
        assert_eq!(
            rows[0],
            json!({
                "item_id": IT_WEAK, "item_name": "Headshot Booster", "item_image_url": null,
                "games": 30, "wins": 6,
                "avg_purchase_s": 600.0, "global_avg_purchase_s": 540.0, "purchase_timing_delta_s": 60.0,
                "hero_games": 49, "hero_winrate": 0.3265, "field_winrate": 0.5, "field_winrate_without": 0.5,
                "winrate": 0.2, "ci_low": 0.126, "ci_high": 0.3023,
                "global_matches": 500, "global_rate": 0.3265, "adjusted_rate": 0.2316,
                "delta": -0.0949, "raw_delta": -0.1265, "verdict": "clear_weakness", "verdict_reason": null,
            })
        );
        assert_eq!((&rows[1]["item_id"], &rows[1]["purchase_timing_delta_s"]), (&json!(IT_WATCH), &json!(50.0)));
    }

    // ── Rank brackets ────────────────────────────────────────────────────────

    /// A range that split a stored bracket would silently drop it. The full range must stay
    /// the full range, so that matches with an unknown badge still count.
    #[test]
    fn badge_ranges_snap_out_to_decade_edges() {
        for (asked, snapped) in [((65, 65), (60, 69)), ((35, 72), (30, 79)), ((0, 116), (0, 116))] {
            let scope = at_badges(asked.0, asked.1).snapped();
            assert_eq!((scope.badge_min, scope.badge_max), snapped);
            assert_eq!(scope.is_full_badge_range(), asked == (0, 116));
        }
    }

    // Clear of the seeded rows.
    const HERO: i64 = 777;
    const ENEMY_HERO: i64 = 778;
    const ITEM: i64 = 779;

    /// Every decade bracket with 10 games, and 1, 2, 3... 12 wins, so that a sum can't be
    /// mistaken for a single row.
    fn seed_decade_brackets(world: &World) {
        for (i, badge_min) in (0..=110).step_by(10).enumerate() {
            let badge_max = if badge_min == 110 { 116 } else { badge_min + 9 };
            let wins = i as i64 + 1;
            world.exec(
                "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                                                    wins, matches, fetched_at)
                 VALUES (?, ?, ?, 0, ?, ?, ?, 10, ?)",
                params![SNAPSHOT, HERO, ENEMY_HERO, badge_min, badge_max, wins, JUNE],
            );
            world.exec(
                "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                                      wins, matches, avg_purchase_s, fetched_at)
                 VALUES (?, ?, ?, 0, ?, ?, ?, 10, 300.0, ?)",
                params![SNAPSHOT, HERO, ITEM, badge_min, badge_max, wins, JUNE],
            );
        }
    }

    #[test]
    fn a_baseline_sums_exactly_the_brackets_in_range() {
        let world = World::seeded();
        seed_decade_brackets(&world);
        // Badges 60-69 are the seventh bracket.
        for (scope, wins, matches) in [(Scope::default(), 78, 120), (at_badges(60, 69), 7, 10)] {
            let eras = StoredEras::of(&world.db, &scope).unwrap();
            let matchups = baseline_matchups(&world.db, &scope, &eras, SNAPSHOT).unwrap();
            assert_eq!(matchups[&Cell { group: (HERO, ENEMY_HERO), era_id: Some(0) }], WinCount { wins, matches });
            let items = baseline_item_stats(&world.db, &scope, &[0], HERO, SNAPSHOT).unwrap();
            let item = items[&Cell { group: ITEM, era_id: Some(0) }];
            assert_eq!((item.wins, item.matches), (wins, matches));
            assert_eq!(item.avg_purchase_s, Some(300.0));
        }
    }

    /// One entry per tier, low to high, because the badge filter only partitions cleanly by
    /// tier (api-findings, finding 6).
    #[test]
    fn the_rank_selector_lists_tiers() {
        let world = World::seeded();
        for (tier, name) in [(0, "Obscurus"), (1, "Initiate"), (8, "Oracle")] {
            world.exec(
                "INSERT INTO ranks(rank_system, tier, name, color, fetched_at) VALUES ('seasonal', ?, ?, '#abcdef', ?)",
                params![tier, name, JUNE],
            );
        }
        let rows = to_json(ranks(&world.ctx(), &Scope::default()).unwrap());
        let tiers: Vec<_> = rows.as_array().unwrap().iter().map(|row| &row["tier"]).collect();
        assert_eq!(tiers, [0, 1, 8]);
        let oracle = rows[2].as_object().unwrap();
        let mut keys: Vec<&str> = oracle.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["badge_url", "color", "earlier_name", "name", "renamed_at", "tier"]);
        assert_eq!(oracle["name"], "Oracle");
        assert!(oracle["badge_url"].as_str().unwrap().ends_with("rank8/badge_lg.png"));
    }
}

mod overview_page {
    use api::scope::Scope;
    use api::service::overview::{overview, sync_status};

    use crate::world::{HERO_ME, World, json};

    /// Only what a user is waiting for counts as queue depth: the backfill of an old
    /// history and the matches not yet parsed upstream are background work.
    #[test]
    fn sync_status_reports_backfill_separately() {
        let world = World::empty();
        for (id, status) in (1..).zip(["pending", "pending", "failed", "backfill", "deferred", "fetched"]) {
            world.exec(
                "INSERT INTO fetch_queue(match_id, discovered_at, status) VALUES (?, '2026-06-11', ?)",
                (id, status),
            );
        }
        let status = sync_status(&world.ctx()).unwrap();
        assert_eq!((status.backfill, status.queue["backfill"], status.queue_depth), (1, 1, 3));
    }

    #[test]
    fn recent_matches_carry_the_hero_image() {
        let world = World::seeded();
        world.exec("UPDATE heroes SET image_url = 'http://img/7.png' WHERE hero_id = ?", [HERO_ME]);
        let body = json(overview(&world.ctx(), &Scope::default(), true).unwrap());
        let recent = body["last_matches"].as_array().unwrap();
        assert!(!recent.is_empty());
        for row in recent {
            // A hero without art still has the key.
            let expected = if row["hero_id"] == HERO_ME { "http://img/7.png".into() } else { serde_json::Value::Null };
            assert_eq!(row.get("image_url"), Some(&expected));
        }
    }
}
