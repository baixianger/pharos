
CREATE TABLE guest_discovery_fair_clock (singleton INTEGER PRIMARY KEY NOT NULL CHECK(singleton=1),clock INTEGER NOT NULL CHECK(clock>=0)) STRICT;
INSERT INTO guest_discovery_fair_clock VALUES(1,0);
CREATE TABLE guest_discovery_fair_partitions (partition_id TEXT PRIMARY KEY NOT NULL,last_claim INTEGER NOT NULL CHECK(last_claim>=0)) STRICT;
CREATE TABLE guest_discovery_fair_events (event_id TEXT PRIMARY KEY NOT NULL REFERENCES guest_discovery_outbox(event_id),partition_id TEXT NOT NULL REFERENCES guest_discovery_fair_partitions(partition_id)) STRICT;
