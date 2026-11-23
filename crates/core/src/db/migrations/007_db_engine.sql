ALTER TABLE db_connections ADD COLUMN engine TEXT NOT NULL DEFAULT 'mysql' CHECK (engine IN ('mysql', 'postgres'));
ALTER TABLE db_connections ADD COLUMN "database" TEXT NOT NULL DEFAULT '';
