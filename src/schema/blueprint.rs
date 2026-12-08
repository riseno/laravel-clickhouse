use super::{Expression, literal, quote, quote_table, words};

/// The precision of `date_time`, `timestamp` and `time` columns, in digits after the second, as
/// Laravel's `DB_TIME_PRECISION` defaults to.
const TIME_PRECISION: u8 = 6;

/// A table's columns, indexes and settings, which a [`Schema::create`](super::Schema::create) or
/// [`Schema::alter`](super::Schema::alter) closure describes.
///
/// The column methods take Laravel's names where a ClickHouse type matches, and the table methods
/// set what ClickHouse needs: the [`engine`](Self::engine), the [`order_by`](Self::order_by) key,
/// and optionally a [`partition_by`](Self::partition_by), [`primary`](Self::primary) key,
/// [`sample_by`](Self::sample_by) key, [`ttl`](Self::ttl) and [`setting`](Self::setting)s. Keys,
/// TTLs, indexes and checks are SQL expressions, as in `toYYYYMM(viewed_at)`, while table and
/// column names are quoted.
///
/// ClickHouse has no auto-increment, so there's no `id()`. Give a table a
/// `table.uuid("id").default(raw("generateUUIDv4()"))`, or a key that's already in the data.
#[derive(Debug)]
pub struct Blueprint {
    table: String,
    columns: Vec<ColumnDefinition>,
    commands: Vec<Command>,
    engine: Option<String>,
    replicated: bool,
    order_by: Option<Vec<String>>,
    primary: Option<Vec<String>>,
    partition_by: Option<String>,
    sample_by: Option<String>,
    ttl: Option<String>,
    settings: Vec<(String, Expression)>,
    comment: Option<String>,
}

/// A change to the table other than adding or changing a column, in the order the closure made it.
#[derive(Debug)]
enum Command {
    Index(IndexDefinition),
    Check { name: String, condition: String },
    DropColumn(String),
    RenameColumn { from: String, to: String },
    CommentColumn { column: String, comment: String },
    DropIndex(String),
    DropCheck(String),
}

impl Blueprint {
    pub(super) const fn new(table: String) -> Self {
        Self {
            table,
            columns: Vec::new(),
            commands: Vec::new(),
            engine: None,
            replicated: false,
            order_by: None,
            primary: None,
            partition_by: None,
            sample_by: None,
            ttl: None,
            settings: Vec::new(),
            comment: None,
        }
    }

    fn push(&mut self, name: impl Into<String>, kind: Type) -> &mut ColumnDefinition {
        self.columns
            .push_mut(ColumnDefinition::new(name.into(), kind))
    }

    fn integer_column(
        &mut self,
        name: impl Into<String>,
        bits: u8,
        unsigned: bool,
    ) -> &mut ColumnDefinition {
        self.push(name, Type::Integer { bits, unsigned })
    }

    /// An `Int32`. [`unsigned`](ColumnDefinition::unsigned) makes it a `UInt32`.
    pub fn integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 32, false)
    }

    /// An `Int64`.
    pub fn big_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 64, false)
    }

    /// An `Int32`, since ClickHouse has no 24-bit integer.
    pub fn medium_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 32, false)
    }

    /// An `Int16`.
    pub fn small_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 16, false)
    }

    /// An `Int8`.
    pub fn tiny_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 8, false)
    }

    /// A `UInt32`.
    pub fn unsigned_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 32, true)
    }

    /// A `UInt64`.
    pub fn unsigned_big_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 64, true)
    }

    /// A `UInt32`.
    pub fn unsigned_medium_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 32, true)
    }

    /// A `UInt16`.
    pub fn unsigned_small_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 16, true)
    }

    /// A `UInt8`.
    pub fn unsigned_tiny_integer(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.integer_column(name, 8, true)
    }

    /// A `Float32`, or a `Float64` with a [`precision`](ColumnDefinition::precision) above 24 bits.
    pub fn float(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.push(name, Type::Float { bits: 24 })
    }

    /// A `Float64`.
    pub fn double(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.push(name, Type::Float { bits: 53 })
    }

    /// A `Decimal(total, places)`: `total` digits, `places` of them after the decimal point.
    pub fn decimal(
        &mut self,
        name: impl Into<String>,
        total: u8,
        places: u8,
    ) -> &mut ColumnDefinition {
        self.column(name, &format!("Decimal({total}, {places})"))
    }

    /// A `Bool`.
    pub fn boolean(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.column(name, "Bool")
    }

    /// A `String`. ClickHouse strings have no length, so `char`, `string` and the text types are
    /// all `String`. [`low_cardinality`](ColumnDefinition::low_cardinality) suits one with few
    /// distinct values.
    pub fn string(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.column(name, "String")
    }

    /// A `String`.
    pub fn char(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.string(name)
    }

    /// A `String`.
    pub fn tiny_text(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.string(name)
    }

    /// A `String`.
    pub fn text(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.string(name)
    }

    /// A `String`.
    pub fn medium_text(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.string(name)
    }

    /// A `String`.
    pub fn long_text(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.string(name)
    }

    /// An `Enum` of the values, which ClickHouse numbers from 1 and stores in one or two bytes.
    pub fn enumeration(
        &mut self,
        name: impl Into<String>,
        values: impl IntoColumns,
    ) -> &mut ColumnDefinition {
        let values: Vec<_> = values
            .into_columns()
            .iter()
            .map(|value| literal(value))
            .collect();
        self.column(name, &format!("Enum({})", values.join(", ")))
    }

    /// A `JSON` document.
    pub fn json(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.column(name, "JSON")
    }

    /// A `JSON` document, as [`json`](Self::json) is.
    pub fn jsonb(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.json(name)
    }

    /// A `Date32`, a calendar date from 1900 to 2299.
    pub fn date(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.push(name, Type::Date)
    }

    /// A `DateTime64(6)`: a wall-clock date and time, in the server's time zone, to the
    /// microsecond unless a [`precision`](ColumnDefinition::precision) sets another.
    pub fn date_time(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.push(
            name,
            Type::DateTime {
                precision: TIME_PRECISION,
                utc: false,
            },
        )
    }

    /// A `DateTime64(6, 'UTC')`: a moment in time, to the microsecond unless a
    /// [`precision`](ColumnDefinition::precision) sets another.
    pub fn timestamp(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.push(
            name,
            Type::DateTime {
                precision: TIME_PRECISION,
                utc: true,
            },
        )
    }

    /// A `Time64(6)`: a time of day, to the microsecond unless a
    /// [`precision`](ColumnDefinition::precision) sets another.
    pub fn time(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.push(
            name,
            Type::Time {
                precision: TIME_PRECISION,
            },
        )
    }

    /// A `UInt16`.
    pub fn year(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.unsigned_small_integer(name)
    }

    /// A `String`, which holds any bytes.
    pub fn binary(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.string(name)
    }

    /// A `UUID`.
    pub fn uuid(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.column(name, "UUID")
    }

    /// A `FixedString(26)`, the length of a ULID.
    pub fn ulid(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.column(name, "FixedString(26)")
    }

    /// An `IPv6`, which also holds IPv4 addresses, mapped as `::ffff:192.0.2.1`.
    pub fn ip_address(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.ip_v6(name)
    }

    /// An `IPv4`.
    pub fn ip_v4(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.column(name, "IPv4")
    }

    /// An `IPv6`.
    pub fn ip_v6(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.column(name, "IPv6")
    }

    /// A `String`.
    pub fn mac_address(&mut self, name: impl Into<String>) -> &mut ColumnDefinition {
        self.string(name)
    }

    /// An `Array(Float32)` for an embedding, with a check that each has `dimensions` values.
    pub fn vector(&mut self, name: impl Into<String>, dimensions: u32) -> &mut ColumnDefinition {
        let name = name.into();
        let check = format!("{}_{name}_dimensions", table_name(&self.table));
        self.check(check, format!("length({}) = {dimensions}", quote(&name)));
        self.column(name, "Array(Float32)")
    }

    /// An `Array` of `element`, a ClickHouse type such as `"String"` or `"LowCardinality(String)"`.
    pub fn array(&mut self, name: impl Into<String>, element: &str) -> &mut ColumnDefinition {
        self.column(name, &format!("Array({element})"))
    }

    /// A `Map` from `key` to `value`, ClickHouse types such as `"String"` and `"UInt64"`.
    pub fn map(
        &mut self,
        name: impl Into<String>,
        key: &str,
        value: &str,
    ) -> &mut ColumnDefinition {
        self.column(name, &format!("Map({key}, {value})"))
    }

    /// A column of any ClickHouse type, written as ClickHouse writes it, such as
    /// `"AggregateFunction(uniq, UUID)"` for an `AggregatingMergeTree`, or `"FixedString(2)"`.
    pub fn column(&mut self, name: impl Into<String>, kind: &str) -> &mut ColumnDefinition {
        self.push(name, Type::Other(kind.to_owned()))
    }

    /// The table engine, as ClickHouse writes it, such as `"ReplacingMergeTree(version)"`,
    /// `"SummingMergeTree((views, visitors))"`, `"AggregatingMergeTree"` or
    /// `"CollapsingMergeTree(sign)"`. Without it, the table is a `MergeTree`.
    pub fn engine(&mut self, engine: impl Into<String>) {
        self.engine = Some(engine.into());
    }

    /// Makes the engine its `Replicated` form, such as `ReplicatedReplacingMergeTree`, when the
    /// connection has a cluster, so the same migration runs on a single server without Keeper. Each
    /// replica's path in Keeper is the server's `default_replica_path`, which is
    /// `/clickhouse/tables/{uuid}/{shard}` unless the server sets another.
    pub fn replicated(&mut self) {
        self.replicated = true;
    }

    /// The sorting key, which MergeTree tables need: one column or expression, or several, such as
    /// `["site_id", "toDate(viewed_at)"]`. An empty list is `ORDER BY tuple()`, for no sorting.
    pub fn order_by(&mut self, columns: impl IntoColumns) {
        self.order_by = Some(columns.into_columns());
    }

    /// The primary key, a prefix of the [`order_by`](Self::order_by) key. Without it, the primary
    /// key is the sorting key.
    pub fn primary(&mut self, columns: impl IntoColumns) {
        self.primary = Some(columns.into_columns());
    }

    /// The partition key, such as `"toYYYYMM(viewed_at)"`.
    pub fn partition_by(&mut self, expression: impl Into<String>) {
        self.partition_by = Some(expression.into());
    }

    /// The sampling key, such as `"intHash32(visitor_id)"`, which the primary key must include,
    /// so the query builder's [`sample`](crate::Builder::sample) can read a share of the rows.
    pub fn sample_by(&mut self, expression: impl Into<String>) {
        self.sample_by = Some(expression.into());
    }

    /// When rows expire, such as `"viewed_at + INTERVAL 90 DAY"`.
    pub fn ttl(&mut self, expression: impl Into<String>) {
        self.ttl = Some(expression.into());
    }

    /// A MergeTree setting, such as `setting("index_granularity", 8192)`.
    pub fn setting(&mut self, name: impl Into<String>, value: impl Into<Expression>) {
        self.settings.push((name.into(), value.into()));
    }

    /// A comment on the table.
    pub fn comment(&mut self, comment: impl Into<String>) {
        self.comment = Some(comment.into());
    }

    /// A data-skipping index on one column or expression, or several, named
    /// `{table}_{columns}_index` unless [`name`](IndexDefinition::name) names it. It's a `minmax`
    /// index unless [`algorithm`](IndexDefinition::algorithm) sets another type.
    ///
    /// An index added in `alter` covers the rows inserted after it. Run `ALTER TABLE ..
    /// MATERIALIZE INDEX` to build it for the rows already there.
    pub fn index(&mut self, columns: impl IntoColumns) -> &mut IndexDefinition {
        let index = IndexDefinition::new(columns.into_columns());
        let Command::Index(index) = self.commands.push_mut(Command::Index(index)) else {
            unreachable!("an index was pushed");
        };
        index
    }

    /// A constraint that every inserted row must meet, such as `check("positive", "views >= 0")`.
    pub fn check(&mut self, name: impl Into<String>, condition: impl Into<String>) {
        self.commands.push(Command::Check {
            name: name.into(),
            condition: condition.into(),
        });
    }

    /// Drops one column, or several.
    pub fn drop_column(&mut self, columns: impl IntoColumns) {
        self.commands
            .extend(columns.into_columns().into_iter().map(Command::DropColumn));
    }

    /// Renames a column.
    pub fn rename_column(&mut self, from: impl Into<String>, to: impl Into<String>) {
        self.commands.push(Command::RenameColumn {
            from: from.into(),
            to: to.into(),
        });
    }

    /// Sets a column's comment, without restating its type as [`change`](ColumnDefinition::change)
    /// does.
    pub fn comment_column(&mut self, column: impl Into<String>, comment: impl Into<String>) {
        self.commands.push(Command::CommentColumn {
            column: column.into(),
            comment: comment.into(),
        });
    }

    /// Drops an index by its name, such as `page_views_path_index`.
    pub fn drop_index(&mut self, name: impl Into<String>) {
        self.commands.push(Command::DropIndex(name.into()));
    }

    /// Drops a [`check`](Self::check) by its name.
    pub fn drop_check(&mut self, name: impl Into<String>) {
        self.commands.push(Command::DropCheck(name.into()));
    }

    /// The `CREATE TABLE` statement.
    pub(super) fn create(&self, on_cluster: &str) -> Result<String, String> {
        let mut definitions = self
            .columns
            .iter()
            .map(ColumnDefinition::sql)
            .collect::<Result<Vec<_>, _>>()?;
        for command in &self.commands {
            definitions.push(match command {
                Command::Index(index) => format!("INDEX {}", index.sql(&self.table)),
                Command::Check { name, condition } => {
                    format!("CONSTRAINT {} CHECK {condition}", quote(name))
                }
                _ => return Err(format!("`{}` only applies in `alter`", command.method())),
            });
        }

        let mut sql = words(["CREATE TABLE", &quote_table(&self.table), on_cluster]);
        sql.push_str(&format!(
            " ({}) ENGINE = {}",
            definitions.join(", "),
            self.engine_sql(on_cluster)?
        ));
        let clauses = [
            ("ORDER BY", self.order_by.as_deref().map(key)),
            ("PARTITION BY", self.partition_by.clone()),
            ("PRIMARY KEY", self.primary.as_deref().map(key)),
            ("SAMPLE BY", self.sample_by.clone()),
            ("TTL", self.ttl.clone()),
            ("SETTINGS", self.settings()),
            ("COMMENT", self.comment.as_deref().map(literal)),
        ];
        for (clause, value) in clauses {
            if let Some(value) = value {
                sql.push_str(&format!(" {clause} {value}"));
            }
        }

        Ok(sql)
    }

    /// The `ALTER TABLE` statement, or none when the blueprint changes nothing.
    pub(super) fn alter(&self, on_cluster: &str) -> Result<Vec<String>, String> {
        let fixed = [
            ("engine", self.engine.is_some()),
            ("replicated", self.replicated),
            ("primary", self.primary.is_some()),
            ("partition_by", self.partition_by.is_some()),
        ];
        if let Some((method, _)) = fixed.iter().find(|(_, set)| *set) {
            return Err(format!(
                "`{method}` can't change in `alter`; create a new table and copy the rows into it"
            ));
        }

        let mut commands = Vec::new();
        for column in &self.columns {
            let verb = if column.change { "MODIFY" } else { "ADD" };
            commands.push(format!("{verb} COLUMN {}", column.sql()?));
        }
        for command in &self.commands {
            commands.push(match command {
                Command::Index(index) => format!("ADD INDEX {}", index.sql(&self.table)),
                Command::Check { name, condition } => {
                    format!("ADD CONSTRAINT {} CHECK {condition}", quote(name))
                }
                Command::DropColumn(column) => format!("DROP COLUMN {}", quote(column)),
                Command::RenameColumn { from, to } => {
                    format!("RENAME COLUMN {} TO {}", quote(from), quote(to))
                }
                Command::CommentColumn { column, comment } => {
                    format!("COMMENT COLUMN {} {}", quote(column), literal(comment))
                }
                Command::DropIndex(name) => format!("DROP INDEX {}", quote(name)),
                Command::DropCheck(name) => format!("DROP CONSTRAINT {}", quote(name)),
            });
        }
        let modifications = [
            ("ORDER BY", self.order_by.as_deref().map(key)),
            ("SAMPLE BY", self.sample_by.clone()),
            ("TTL", self.ttl.clone()),
            ("COMMENT", self.comment.as_deref().map(literal)),
            // Last, since a list of settings would read a command after it as another setting.
            ("SETTING", self.settings()),
        ];
        for (clause, value) in modifications {
            if let Some(value) = value {
                commands.push(format!("MODIFY {clause} {value}"));
            }
        }

        if commands.is_empty() {
            return Ok(Vec::new());
        }
        let table = words(["ALTER TABLE", &quote_table(&self.table), on_cluster]);
        Ok(vec![format!("{table} {}", commands.join(", "))])
    }

    /// The engine, in its `Replicated` form on a cluster when the blueprint asks for it.
    fn engine_sql(&self, on_cluster: &str) -> Result<String, String> {
        let engine = self.engine.as_deref().unwrap_or("MergeTree");
        let name = engine
            .split_once('(')
            .map_or(engine, |(name, _)| name)
            .trim();
        if !self.replicated || name.starts_with("Replicated") {
            return Ok(engine.to_owned());
        }
        if !name.ends_with("MergeTree") {
            return Err(format!(
                "`{name}` has no `Replicated` form, so `replicated` doesn't apply"
            ));
        }

        Ok(if on_cluster.is_empty() {
            engine.to_owned()
        } else {
            format!("Replicated{engine}")
        })
    }

    fn settings(&self) -> Option<String> {
        let settings: Vec<_> = self
            .settings
            .iter()
            .map(|(name, value)| format!("{name} = {value}"))
            .collect();

        (!settings.is_empty()).then(|| settings.join(", "))
    }
}

impl Command {
    /// The blueprint method that adds it.
    const fn method(&self) -> &'static str {
        match self {
            Self::Index(_) => "index",
            Self::Check { .. } => "check",
            Self::DropColumn(_) => "drop_column",
            Self::RenameColumn { .. } => "rename_column",
            Self::CommentColumn { .. } => "comment_column",
            Self::DropIndex(_) => "drop_index",
            Self::DropCheck(_) => "drop_check",
        }
    }
}

/// A column that a [`Blueprint`] adds, or changes with [`change`](Self::change). Its modifiers
/// chain, as in `table.string("referrer").nullable().comment("Where the visit came from")`.
#[derive(Debug)]
pub struct ColumnDefinition {
    name: String,
    kind: Type,
    nullable: bool,
    low_cardinality: bool,
    value: Option<ColumnValue>,
    comment: Option<String>,
    codec: Option<String>,
    change: bool,
    /// The first modifier that doesn't apply to the column's type, which fails the change.
    misuse: Option<String>,
}

/// What a column holds when an insert doesn't set it, or the expression that computes it.
#[derive(Debug)]
enum ColumnValue {
    Default(Expression),
    CurrentTime,
    Materialized(String),
    Alias(String),
}

/// A column type. Sizes and precisions are part of the type, so a modifier that sets one can't
/// apply to a type without it.
#[derive(Debug)]
enum Type {
    Integer { bits: u8, unsigned: bool },
    Float { bits: u8 },
    Date,
    DateTime { precision: u8, utc: bool },
    Time { precision: u8 },
    Other(String),
}

impl ColumnDefinition {
    const fn new(name: String, kind: Type) -> Self {
        Self {
            name,
            kind,
            nullable: false,
            low_cardinality: false,
            value: None,
            comment: None,
            codec: None,
            change: false,
            misuse: None,
        }
    }

    fn misused(&mut self, modifier: &str) -> &mut Self {
        if self.misuse.is_none() {
            self.misuse = Some(format!(
                "`{modifier}` doesn't apply to column `{}`, a {}",
                self.name,
                self.kind.sql()
            ));
        }
        self
    }

    /// Allows NULL, as `Nullable(T)`. ClickHouse stores a mask beside a nullable column, so
    /// prefer a [`default`](Self::default) where an empty value will do.
    pub const fn nullable(&mut self) -> &mut Self {
        self.nullable = true;
        self
    }

    /// Stores the values in a dictionary, as `LowCardinality(T)`, which is smaller and faster for
    /// a column with up to about 10,000 distinct values, such as a country or a browser.
    pub const fn low_cardinality(&mut self) -> &mut Self {
        self.low_cardinality = true;
        self
    }

    /// Makes an integer unsigned, as `UInt32` for an `integer`.
    pub fn unsigned(&mut self) -> &mut Self {
        match &mut self.kind {
            Type::Integer { unsigned, .. } => {
                *unsigned = true;
                self
            }
            _ => self.misused("unsigned"),
        }
    }

    /// Sets the digits after the second of a `date_time`, `timestamp` or `time`, from 0 to 9, or
    /// the bits of a `float`, which is a `Float64` above 24.
    pub fn precision(&mut self, digits: u8) -> &mut Self {
        match &mut self.kind {
            Type::DateTime { precision, .. } | Type::Time { precision } => {
                *precision = digits;
                self
            }
            Type::Float { bits } => {
                *bits = digits;
                self
            }
            _ => self.misused("precision"),
        }
    }

    /// What an insert that leaves the column out writes: a literal such as `"draft"`, `0` or
    /// `false`, or an expression from [`raw`](super::raw), such as `raw("generateUUIDv4()")`.
    pub fn default(&mut self, value: impl Into<Expression>) -> &mut Self {
        self.value = Some(ColumnValue::Default(value.into()));
        self
    }

    /// Defaults a `date` to `today()`, and a `date_time` or `timestamp` to `now64()`.
    pub fn use_current(&mut self) -> &mut Self {
        match self.kind {
            Type::Date | Type::DateTime { .. } => {
                self.value = Some(ColumnValue::CurrentTime);
                self
            }
            _ => self.misused("use_current"),
        }
    }

    /// Computes the column from the row when it's inserted, as `MATERIALIZED expression`.
    /// `SELECT *` leaves it out.
    pub fn stored_as(&mut self, expression: impl Into<String>) -> &mut Self {
        self.value = Some(ColumnValue::Materialized(expression.into()));
        self
    }

    /// Computes the column when it's read, as `ALIAS expression`, without storing it.
    pub fn virtual_as(&mut self, expression: impl Into<String>) -> &mut Self {
        self.value = Some(ColumnValue::Alias(expression.into()));
        self
    }

    /// A comment on the column.
    pub fn comment(&mut self, comment: impl Into<String>) -> &mut Self {
        self.comment = Some(comment.into());
        self
    }

    /// How the column is compressed, such as `"Delta, ZSTD(1)"`, instead of the server's default.
    pub fn codec(&mut self, codec: impl Into<String>) -> &mut Self {
        self.codec = Some(codec.into());
        self
    }

    /// In `alter`, replaces the column's definition with this one, as `MODIFY COLUMN`. Include
    /// every modifier the column should keep.
    pub const fn change(&mut self) -> &mut Self {
        self.change = true;
        self
    }

    fn sql(&self) -> Result<String, String> {
        if let Some(misuse) = &self.misuse {
            return Err(misuse.clone());
        }

        let mut kind = self.kind.sql();
        if self.nullable {
            kind = format!("Nullable({kind})");
        }
        if self.low_cardinality {
            kind = format!("LowCardinality({kind})");
        }
        let mut sql = format!("{} {kind}", quote(&self.name));
        let value = match (&self.value, &self.kind) {
            (None, _) => None,
            (Some(ColumnValue::Default(value)), _) => Some(format!("DEFAULT {value}")),
            (Some(ColumnValue::CurrentTime), Type::DateTime { precision, .. }) => {
                Some(format!("DEFAULT now64({precision})"))
            }
            (Some(ColumnValue::CurrentTime), _) => Some("DEFAULT today()".to_owned()),
            (Some(ColumnValue::Materialized(expression)), _) => {
                Some(format!("MATERIALIZED {expression}"))
            }
            (Some(ColumnValue::Alias(expression)), _) => Some(format!("ALIAS {expression}")),
        };
        let comment = self
            .comment
            .as_deref()
            .map(|comment| format!("COMMENT {}", literal(comment)));
        let codec = self.codec.as_ref().map(|codec| format!("CODEC({codec})"));
        // Servers before 26.1 take the modifiers only in this order.
        for modifier in [value, comment, codec].into_iter().flatten() {
            sql.push_str(&format!(" {modifier}"));
        }

        Ok(sql)
    }
}

impl Type {
    fn sql(&self) -> String {
        match self {
            Self::Integer { bits, unsigned } => {
                format!("{}Int{bits}", if *unsigned { "U" } else { "" })
            }
            Self::Float { bits } if *bits <= 24 => "Float32".to_owned(),
            Self::Float { .. } => "Float64".to_owned(),
            Self::Date => "Date32".to_owned(),
            Self::DateTime {
                precision,
                utc: false,
            } => format!("DateTime64({precision})"),
            Self::DateTime {
                precision,
                utc: true,
            } => format!("DateTime64({precision}, 'UTC')"),
            Self::Time { precision } => format!("Time64({precision})"),
            Self::Other(kind) => kind.clone(),
        }
    }
}

/// A data-skipping index that [`Blueprint::index`] adds.
#[derive(Debug)]
pub struct IndexDefinition {
    columns: Vec<String>,
    name: Option<String>,
    algorithm: String,
    granularity: Option<u32>,
}

impl IndexDefinition {
    fn new(columns: Vec<String>) -> Self {
        Self {
            columns,
            name: None,
            algorithm: "minmax".to_owned(),
            granularity: None,
        }
    }

    /// Names the index, instead of `{table}_{columns}_index`.
    pub fn name(&mut self, name: impl Into<String>) -> &mut Self {
        self.name = Some(name.into());
        self
    }

    /// The index type, such as `"bloom_filter"`, `"set(100)"` or `"tokenbf_v1(8192, 3, 0)"`,
    /// instead of `minmax`.
    pub fn algorithm(&mut self, algorithm: impl Into<String>) -> &mut Self {
        self.algorithm = algorithm.into();
        self
    }

    /// How many granules each block of the index covers, instead of the server's default of 1.
    pub const fn granularity(&mut self, granularity: u32) -> &mut Self {
        self.granularity = Some(granularity);
        self
    }

    /// `name expression TYPE algorithm [GRANULARITY n]`.
    fn sql(&self, table: &str) -> String {
        let name = self
            .name
            .clone()
            .unwrap_or_else(|| format!("{}_{}_index", table_name(table), self.columns.join("_")));
        let mut sql = format!(
            "{} {} TYPE {}",
            quote(&name),
            key(&self.columns),
            self.algorithm
        );
        if let Some(granularity) = self.granularity {
            sql.push_str(&format!(" GRANULARITY {granularity}"));
        }

        sql
    }
}

/// One column or expression, or several, as [`Blueprint::order_by`], [`Blueprint::index`] and
/// [`Blueprint::drop_column`] take them.
pub trait IntoColumns {
    /// The columns.
    fn into_columns(self) -> Vec<String>;
}

impl IntoColumns for &str {
    fn into_columns(self) -> Vec<String> {
        vec![self.to_owned()]
    }
}

impl IntoColumns for String {
    fn into_columns(self) -> Vec<String> {
        vec![self]
    }
}

impl<T: Into<String>, const N: usize> IntoColumns for [T; N] {
    fn into_columns(self) -> Vec<String> {
        self.into_iter().map(Into::into).collect()
    }
}

impl<T: Into<String>> IntoColumns for Vec<T> {
    fn into_columns(self) -> Vec<String> {
        self.into_iter().map(Into::into).collect()
    }
}

/// A key or index expression: one column as it is, several as a tuple, and none as `tuple()`.
fn key(columns: &[String]) -> String {
    match columns {
        [] => "tuple()".to_owned(),
        [column] => column.clone(),
        columns => format!("({})", columns.join(", ")),
    }
}

/// The table's name without its database.
fn table_name(table: &str) -> &str {
    table.split_once('.').map_or(table, |(_, table)| table)
}
