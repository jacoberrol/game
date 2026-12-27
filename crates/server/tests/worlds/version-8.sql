-- A world as version 8 of the format saved it. Tests open it with the newest version.
-- Never change this file.
PRAGMA application_id = 1734438245;
PRAGMA user_version = 8;
CREATE TABLE world (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    seed INTEGER NOT NULL,
    steps INTEGER NOT NULL DEFAULT 0,
    identity INTEGER NOT NULL DEFAULT 0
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
CREATE TABLE accounts (
    number INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    token BLOB NOT NULL UNIQUE
) STRICT;
CREATE TABLE invites (
    number INTEGER PRIMARY KEY,
    code BLOB NOT NULL UNIQUE,
    name TEXT,
    made INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'used', 'taken back'))
) STRICT;
CREATE TABLE plots (
    x INTEGER NOT NULL,
    z INTEGER NOT NULL,
    owner TEXT NOT NULL,
    home INTEGER NOT NULL CHECK (home IN (0, 1)),
    PRIMARY KEY (x, z)
) STRICT, WITHOUT ROWID;
CREATE TABLE allowed (
    owner TEXT NOT NULL,
    player TEXT NOT NULL,
    PRIMARY KEY (owner, player)
) STRICT, WITHOUT ROWID;
CREATE TABLE cut_trees (
    x INTEGER NOT NULL,
    y INTEGER NOT NULL,
    z INTEGER NOT NULL,
    due INTEGER NOT NULL,
    PRIMARY KEY (x, y, z)
) STRICT, WITHOUT ROWID;
CREATE TABLE shorn_animals (
    x INTEGER NOT NULL,
    z INTEGER NOT NULL,
    number INTEGER NOT NULL,
    due INTEGER NOT NULL,
    PRIMARY KEY (x, z, number)
) STRICT, WITHOUT ROWID;
INSERT INTO world VALUES (1, 42, 5000000000, -7000000000000000001);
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
-- The hash of the token "TOKENOFBEN", and of the codes "USED", "OPEN" and "BACK".
INSERT INTO accounts VALUES (7, 'Ben', X'478F341058353B0406EEBC29CB6AE455CC2E6FE8F0AED907ED1614ED315FD8A9');
INSERT INTO invites VALUES (1, X'F2BA62B091FF9FD9A08DED0EC810D882494BB6B4E7A5C7EFE57241E2C9A4673D', 'Ben', 1766600000, 'used');
INSERT INTO invites VALUES (2, X'6E10953F3E4CA159285C03A116D60C5086727C958DC25B31C39848FFEA1DCDFE', NULL, 4102444800, 'open');
INSERT INTO invites VALUES (3, X'639807A2E01886A2236B9FE1FE9BDBDEA267B9C84C4ACB3AB0858A6A13531B9A', NULL, 1766600000, 'taken back');
-- Ann has three plots, and her home is not the first of them. Ben has none, and allows Ann.
INSERT INTO plots VALUES (0, 62, 'Ann', 0);
INSERT INTO plots VALUES (0, 63, 'Ann', 1);
INSERT INTO plots VALUES (1, 63, 'Ann', 0);
INSERT INTO allowed VALUES ('Ann', 'Ben');
INSERT INTO allowed VALUES ('Ben', 'Ann');
-- Two trees that were cut. The first grows back at the next step.
INSERT INTO cut_trees VALUES (1300, 41, 200, 5000000001);
INSERT INTO cut_trees VALUES (7, 60, 2044, 5000024000);
-- Two animals of one herd that were shorn. The first has its wool back at the next step.
INSERT INTO shorn_animals VALUES (5, 60, 0, 5000000001);
INSERT INTO shorn_animals VALUES (5, 60, 5, 5000024000);
