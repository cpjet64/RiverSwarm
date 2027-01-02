use super::{
    Acceleration, Config, State, Vm,
    storage::{self, Disk},
};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::Duration,
};

// "RSVM". Refuse databases from other applications or a later schema.
const APP_ID: u32 = 0x5253564d;
// Version 1 was an unpublished, disposable prototype without durable
// deletion intent or a binding to the original lease file.
const SCHEMA_VERSION: u32 = 2;
const SCHEMA: &str = "
CREATE TABLE machines(
    id TEXT PRIMARY KEY NOT NULL CHECK(length(id)=32 AND id NOT GLOB '*[^0-9a-f]*'),
    name TEXT NOT NULL, name_key TEXT UNIQUE NOT NULL,
    cpus INTEGER NOT NULL CHECK(cpus BETWEEN 1 AND 64),
    memory_mib INTEGER NOT NULL CHECK(memory_mib BETWEEN 128 AND 262144),
    disk_mib INTEGER NOT NULL CHECK(disk_mib BETWEEN 64 AND 1048576),
    accel TEXT NOT NULL CHECK(accel IN ('native','software')),
    state TEXT NOT NULL CHECK(state IN ('stopped','starting','running','stopping','failed')),
    stop INTEGER NOT NULL DEFAULT 0 CHECK(stop BETWEEN 0 AND 2),
    removing INTEGER NOT NULL DEFAULT 0 CHECK(removing IN (0,1)),
    last_error TEXT
) STRICT;";

fn db(e: rusqlite::Error) -> String {
    format!("VM library: {e}")
}

fn transaction(conn: &Connection) -> Result<Transaction<'_>, String> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(db)
}

fn initialize(conn: &Connection) -> Result<(), String> {
    conn.busy_timeout(Duration::from_secs(4)).map_err(db)?;
    conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;")
        .map_err(db)?;
    let tx = transaction(conn)?;
    let number = |sql| tx.query_row(sql, [], |r| r.get::<_, u32>(0)).map_err(db);
    match (
        number("PRAGMA application_id")?,
        number("PRAGMA user_version")?,
    ) {
        (0, 0) if number("SELECT count(*) FROM sqlite_schema")? == 0 => {
            tx.execute_batch(SCHEMA).map_err(db)?;
            tx.pragma_update(None, "application_id", APP_ID)
                .map_err(db)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(db)?;
        }
        (APP_ID, SCHEMA_VERSION) => {}
        _ => {
            return Err(
                "Unrecognized VM library or unsupported schema. Check the library path.".into(),
            );
        }
    }
    tx.commit().map_err(db)
}

/// Each UI worker or command opens its own connection. Transactions cover
/// only local metadata and file operations, never a running guest or QMP I/O.
pub struct Library {
    conn: Connection,
    machines: PathBuf,
}

impl Library {
    pub fn open_default() -> Result<Self, String> {
        Self::open(&storage::home()?)
    }

    pub fn open(root: &Path) -> Result<Self, String> {
        let machines = storage::prepare(root)?;
        let flags = OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(root.join("library.sqlite3"), flags).map_err(db)?;
        initialize(&conn)?;
        Ok(Self { conn, machines })
    }

    pub fn create(&mut self, mut config: Config) -> Result<Vm, String> {
        config.validate()?;
        config.name = config.name.trim().into();
        let tx = transaction(&self.conn)?;
        let key = config.name.to_lowercase();
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM machines WHERE name_key=?1)",
                [&key],
                |row| row.get::<_, bool>(0),
            )
            .map_err(db)?
        {
            return Err("That VM name is already in use.".into());
        }
        let id = super::random_id()?;
        tx.execute(
            "INSERT INTO machines(id,name,name_key,cpus,memory_mib,disk_mib,accel,state)
              VALUES(?1,?2,?3,?4,?5,?6,?7,'stopped')",
            params![
                id,
                config.name,
                key,
                config.cpus,
                config.memory_mib,
                i64::try_from(config.disk_mib).map_err(|_| "Invalid disk size.")?,
                config.accel.as_str()
            ],
        )
        .map_err(db)?;
        let vm = read_vm(&tx, &id)?;
        let disk = Disk::new(&self.machines, &vm)?;
        disk.create()
            .map_err(|e| format!("Cannot create a private VM disk: {e}"))?;
        tx.commit().map_err(db)?;
        Ok(vm)
    }

    pub fn get(&self, id: &str) -> Result<Vm, String> {
        let tx = transaction(&self.conn)?;
        let vm = self.reconcile(&tx, id)?;
        tx.commit().map_err(db)?;
        Ok(vm)
    }

    pub fn list(&self) -> Result<Vec<Vm>, String> {
        let tx = transaction(&self.conn)?;
        let ids = tx
            .prepare("SELECT id FROM machines ORDER BY name_key")
            .map_err(db)?
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(db)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db)?;
        let vms = ids
            .iter()
            .map(|id| self.reconcile(&tx, id))
            .collect::<Result<_, _>>()?;
        tx.commit().map_err(db)?;
        Ok(vms)
    }

    fn reconcile(&self, tx: &Transaction<'_>, id: &str) -> Result<Vm, String> {
        let mut vm = read_vm(tx, id)?;
        if vm.state.active()
            && Disk::new(&self.machines, &vm)?
                .try_acquire()
                .map_err(|e| format!("Cannot verify the VM lease: {e}"))?
                .is_some()
        {
            vm.state = State::Failed;
            vm.last_error =
                Some("The previous session ended unexpectedly. Check the guest filesystem.".into());
            record_exit(tx, id, vm.last_error.as_deref())?;
        }
        Ok(vm)
    }

    pub fn stop(&mut self, id: &str, force: bool) -> Result<(), String> {
        let tx = transaction(&self.conn)?;
        if !self.reconcile(&tx, id)?.state.active() {
            tx.commit().map_err(db)?;
            return Err("VM is not running.".into());
        }
        // A delayed ordinary shutdown must never cancel an explicit force request.
        tx.execute(
            "UPDATE machines SET state='stopping',stop=max(stop,?2) WHERE id=?1",
            params![id, if force { 2 } else { 1 }],
        )
        .map_err(db)?;
        tx.commit().map_err(db)
    }

    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        let tx = transaction(&self.conn)?;
        let vm = self.reconcile(&tx, id)?;
        if vm.state.active() {
            return Err("Shut down the VM before removing it.".into());
        }
        let disk = Disk::new(&self.machines, &vm)?;
        let resuming = removing(&tx, id)?;
        let lease = disk.stage_delete(resuming)?;
        tx.execute(
            "UPDATE machines SET state='failed',removing=1,
             last_error='Removal incomplete. Confirm removal again to finish.' WHERE id=?1",
            [id],
        )
        .map_err(db)?;
        tx.commit().map_err(db)?;
        // If the host stops between these transactions, the user can
        // explicitly retry deletion. Startup never unlinks files.
        let cleanup = transaction(&self.conn)?;
        disk.finish_delete(lease).map_err(|e| {
            format!("VM removal incomplete. Check machines/{id} before retrying: {e}")
        })?;
        cleanup
            .execute("DELETE FROM machines WHERE id=?1 AND removing=1", [id])
            .map_err(db)?;
        cleanup.commit().map_err(db)
    }

    pub(super) fn start(&self, id: &str) -> Result<(Vm, PathBuf, File), String> {
        let tx = transaction(&self.conn)?;
        let vm = read_vm(&tx, id)?;
        if removing(&tx, id)? {
            return Err("VM removal is incomplete. Confirm removal again to finish.".into());
        }
        let disk = Disk::new(&self.machines, &vm)?;
        let lease = disk.acquire()?;
        tx.execute(
            "UPDATE machines SET state='starting',stop=0,last_error=NULL WHERE id=?1",
            [id],
        )
        .map_err(db)?;
        tx.commit().map_err(db)?;
        Ok((vm, disk.path(), lease))
    }

    pub(super) fn resume_unless_stopped(
        &self,
        id: &str,
        resume: impl FnOnce() -> Result<(), String>,
    ) -> Result<bool, String> {
        // Serialize the last stop check and the small resume write with stop().
        // Never wait for an engine reply under the SQLite writer lock.
        let _guard = transaction(&self.conn)?;
        if self.request(id)? != 0 {
            return Ok(false);
        }
        resume()?;
        Ok(true)
    }

    pub(super) fn running(&self, id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE machines SET state='running' WHERE id=?1 AND stop=0",
                [id],
            )
            .map_err(db)?;
        Ok(())
    }

    pub(super) fn request(&self, id: &str) -> Result<u8, String> {
        self.conn
            .query_row("SELECT stop FROM machines WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .map_err(db)
    }

    pub(super) fn reject_shutdown(&self, id: &str, reason: &str) -> Result<(), String> {
        let detail: String = reason
            .chars()
            .filter(|c| !c.is_control())
            .take(512)
            .collect();
        self.conn
            .execute(
                "UPDATE machines SET state='running',stop=0,last_error=?2
             WHERE id=?1 AND stop=1",
                params![id, format!("Shutdown request failed. {detail}")],
            )
            .map_err(db)?;
        Ok(())
    }

    pub(super) fn finish(&self, id: &str, reason: Option<&str>) -> Result<(), String> {
        record_exit(&self.conn, id, reason)
    }
}

fn removing(conn: &Connection, id: &str) -> Result<bool, String> {
    conn.query_row("SELECT removing FROM machines WHERE id=?1", [id], |row| {
        row.get(0)
    })
    .map_err(db)
}

fn read_vm(conn: &Connection, id: &str) -> Result<Vm, String> {
    storage::valid_id(id)?;
    let (mut cfg, accel, state, last_error) = conn
        .query_row(
            "SELECT name,cpus,memory_mib,disk_mib,accel,state,last_error FROM machines WHERE id=?1",
            [id],
            |r| {
                Ok((
                    Config {
                        name: r.get(0)?,
                        cpus: r.get(1)?,
                        memory_mib: r.get(2)?,
                        disk_mib: r.get::<_, u32>(3)?.into(),
                        accel: Acceleration::Native,
                    },
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()
        .map_err(db)?
        .ok_or("VM not found.")?;
    cfg.accel = Acceleration::parse(&accel)?;
    cfg.validate()?;
    let state = match state.as_str() {
        "stopped" => State::Stopped,
        "starting" => State::Starting,
        "running" => State::Running,
        "stopping" => State::Stopping,
        "failed" => State::Failed,
        _ => return Err("Invalid VM state.".into()),
    };
    Ok(Vm {
        id: id.into(),
        name: cfg.name,
        cpus: cfg.cpus,
        memory_mib: cfg.memory_mib,
        disk_mib: cfg.disk_mib,
        accel: cfg.accel,
        state,
        last_error,
    })
}

fn record_exit(conn: &Connection, id: &str, reason: Option<&str>) -> Result<(), String> {
    let state = if reason.is_some() {
        State::Failed
    } else {
        State::Stopped
    };
    let message = reason.map(|s| {
        s.chars()
            .filter(|c| !c.is_control())
            .take(1024)
            .collect::<String>()
    });
    conn.execute(
        "UPDATE machines SET state=?2,stop=0,last_error=?3 WHERE id=?1",
        params![id, state.as_str(), message],
    )
    .map_err(db)?;
    Ok(())
}
