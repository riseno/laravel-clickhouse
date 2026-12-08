-- Without a `-- migrate:down` section, this migration can't roll back.
OPTIMIZE TABLE daily_views {on_cluster} FINAL;
