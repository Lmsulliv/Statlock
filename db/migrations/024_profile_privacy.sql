-- Schema v24: the verified owner's profile-privacy flag.
--
-- Why: a player can hide their own profile (presentation-spec "Public profiles &
-- sharing"). Only the VERIFIED owner may set it: the user whose Steam login is
-- the account (users.steam_account_id, from Steam OpenID). A user_accounts link
-- is not proof -- any user can add any account -- so the flag lives on users,
-- the one row that proves ownership. steam_account_id is UNIQUE, so one users
-- row stands for exactly one account: the flag is per-account in effect, and a
-- private flag can only exist where a verified owner does. The seeded local
-- user (id 1) has steam_account_id NULL and so can never match an account.
--
-- users.profile_private: 1 = hidden from everyone but this user. Written by the
-- web process only (PUT /api/accounts/{id}/privacy). Ignored with auth off.
--
-- Purely additive: one ADD COLUMN; every existing user comes out 0 (public).

ALTER TABLE users ADD COLUMN profile_private INTEGER NOT NULL DEFAULT 0;
