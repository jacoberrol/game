-- A world as version 4 of the format saved it. Tests open it with the newest version.
-- Never change this file.
PRAGMA application_id = 1734438245;
PRAGMA user_version = 4;
CREATE TABLE world (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    seed INTEGER NOT NULL
) STRICT;
CREATE TABLE items (
    number INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE
) STRICT;
CREATE TABLE chunks (
    x INTEGER NOT NULL,
    z INTEGER NOT NULL,
    y INTEGER NOT NULL,
    blocks BLOB NOT NULL,
    PRIMARY KEY (x, z, y)
) STRICT;
CREATE TABLE players (
    name TEXT NOT NULL PRIMARY KEY,
    x REAL NOT NULL,
    y REAL NOT NULL,
    z REAL NOT NULL,
    yaw REAL NOT NULL,
    pitch REAL NOT NULL
) STRICT;
CREATE TABLE inventories (
    player TEXT NOT NULL,
    item INTEGER NOT NULL,
    count INTEGER NOT NULL CHECK (count > 0),
    PRIMARY KEY (player, item)
) STRICT, WITHOUT ROWID;
CREATE TABLE storages (
    x INTEGER NOT NULL,
    y INTEGER NOT NULL,
    z INTEGER NOT NULL,
    item INTEGER NOT NULL,
    count INTEGER NOT NULL CHECK (count > 0),
    PRIMARY KEY (x, y, z, item)
) STRICT, WITHOUT ROWID;
INSERT INTO world VALUES (1, 42);
INSERT INTO items VALUES (1, 'stone');
INSERT INTO items VALUES (2, 'wood');
INSERT INTO items VALUES (3, 'gone');
INSERT INTO items VALUES (4, 'door');
-- A block of wood in air, at 1, 0, 0 in the chunk, and an open door to the east at 2, 0, 0.
INSERT INTO chunks (x, z, y, blocks) VALUES (31, 32, 1, X'0103000284c00200010101020100fdff01');
INSERT INTO players VALUES ('Ann', 1000.5, 40.0, 1010.25, 1.5, -0.25);
INSERT INTO players VALUES ('Ben', 1000.5, 40.0, 1010.25, 0.0, 0.0);
INSERT INTO inventories VALUES ('Ann', 2, 5000);
INSERT INTO inventories VALUES ('Ann', 3, 7);
INSERT INTO storages VALUES (993, 32, 1024, 1, 12);
INSERT INTO storages VALUES (993, 32, 1024, 3, 9000);
INSERT INTO storages VALUES (0, 127, 2047, 2, 1);
