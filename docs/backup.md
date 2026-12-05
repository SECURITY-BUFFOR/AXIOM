# Backups, restore and upgrades

## Backups

A backup contains the whole database and all uploaded files, encrypted with `BACKUP_KEY`
(PBKDF2-SHA256 key derivation, AES-256-GCM in chunks). Data stays encrypted with
`ENCRYPTION_KEYS` inside it.

* Command line: `axiom backup --output axiom.axiombak` (or `--output -` for stdout):
  `docker compose exec -T axiom axiom backup --output - > axiom.axiombak`.
* Web interface: **Admin → Backup** (superusers), or `POST /api/v1/utils/backup/` with the key.
* The backup log (**Admin → Backup**) shows when backups ran; AXIOM notifies superusers when no
  backup was made for a while.

Keep backups and `deploy/app.env` (with `ENCRYPTION_KEYS` and `BACKUP_KEY`) in different places.

## Restore

`axiom restore --input FILE --yes` **replaces all data** of the instance. It needs the same
`BACKUP_KEY`, the same `ENCRYPTION_KEYS`, and the same or a newer AXIOM version (migrations run
after the restore). Stop `axiom-worker` first:

```sh
docker compose stop axiom-worker
docker compose cp axiom.axiombak axiom:/tmp/restore.axiombak
docker compose exec axiom axiom restore --input /tmp/restore.axiombak --yes
docker compose restart
```

## Archived projects

Finished projects can be archived: the project is encrypted and the key split among the archiving
users' OpenPGP keys (any configured number of them must cooperate to restore). Archives are part
of backups. See **Projects → Archive** and `ARCHIVING_THRESHOLD` in the configuration.

* **Key holders** are the project's members (unless `PROJECT_MEMBERS_CAN_ARCHIVE_PROJECTS` is
  off) and every user with the archiver role, as long as they are active and have registered an
  enabled OpenPGP key under **Profile → Archiving keys**. Each gets one key part, encrypted to
  their newest key. The project's **Archive** card lists who would get one; archiving needs at
  least `ARCHIVING_THRESHOLD` of them.
* The archive holds the project with notes, comments, fieldwork and all files (as **Export with
  notes and files**). The project is removed once the archive is stored.
* **Restoring:** under **Projects → Archived**, each key holder clicks **Release my key share**,
  decrypts the shown message with their private key (`gpg --decrypt`) and pastes the result. When
  enough shares are released, the project is restored (finished, with its members) and the archive
  is deleted. Shares released for a restore that is not completed within three days of the last
  release are forgotten and must be released again.
* Users and keys that hold key parts cannot be deleted while the archive exists (disable a key
  instead).
* **Automatic archiving and deletion** (checked hourly): with
  `AUTOMATICALLY_ARCHIVE_PROJECTS_AFTER`, finished projects are archived that many days after they
  were finished (skipped while they lack enough key holders); with
  `AUTOMATICALLY_DELETE_PROJECTS_AFTER`, archives are deleted that many days after they were made,
  and, when automatic archiving is off, finished projects are deleted that many days after they
  were finished. Projects and archives show the date as `delete_date`.

## Upgrades

```sh
deploy/update.sh                                                # source installs: git pull, build
deploy/update.sh --image registry.example.com/axiom:1.1.0      # installs from images you built and pushed
```

The script makes a backup into `deploy/backups/`, updates (image installs are never rebuilt from
source; without `--image` they pull the configured tags again), restarts (migrations run on
start), waits for AXIOM and runs `axiom check`, which fails the update when the database,
migrations or Redis are not in order. Releases follow semantic versioning; read `CHANGELOG.md` before major
upgrades. Downgrades are not supported: restore the backup made before the upgrade instead.
