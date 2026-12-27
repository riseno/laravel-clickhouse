# Changelog

## 0.5.0

- Supports `laravel-rust` 0.7.0, which it now requires. For `laravel-rust` 0.5, stay on 0.4. There is no release for `laravel-rust` 0.6.
- No changes to the API of either crate: the breaking changes of 0.6.0 and 0.7.0 don't touch them. `laravel-clickhouse-macros` stays on 0.2.0.

## 0.4.0

- Supports `laravel-rust` 0.5.0, which it now requires. For `laravel-rust` 0.4, stay on 0.3.
- No changes to the API of either crate: 0.5.0's breaking changes (job dispatch returning an `Option`, `retry_on_lost_connection` removed, new fields on `App`) don't touch them. `laravel-clickhouse-macros` stays on 0.2.0.

## 0.3.0

- Supports `laravel-rust` 0.4.0, which it now requires. For `laravel-rust` 0.3, stay on 0.2.
- No changes to the API of either crate: 0.4.0's breaking changes (the validation rule arrays, `Ulid`, `load_where`) don't touch them. `laravel-clickhouse-macros` stays on 0.2.0.
- Added the packages.atomesh.io page as the crate's homepage on crates.io.

## 0.2.1

- Reorganized the source into folders and rewrote the README; no API changes.

## 0.2.0

- Supports `laravel-rust` 0.3.0, which it now requires. For `laravel-rust` 0.2, stay on 0.1.
- No changes to the API of either crate: 0.3.0's breaking changes (the database drivers, CSRF's `403`, fallbacks) don't touch them. ClickHouse still can't be a Laravel database driver or take Laravel's `Blueprint`, so the connections and the schema builder stay this crate's own.
- `laravel-clickhouse-macros` ships the MIT license file.

## 0.1.0

- First release: ClickHouse connections from the environment, queries with bound values into typed rows, a select builder, models, batch and streaming inserts, and migrations written with a schema builder or in SQL, run by `clickhouse:migrate`.
