use super::*;
pub struct World {
    pub db: Connection,
    pub now: i64,
    time: i64,
}
impl World {
    pub fn new() -> Self {
        let mut db = Connection::open_in_memory().unwrap();
        init(&mut db).unwrap();
        for (session, agent, project, role) in [
            ("alice", "alice", "p", "coordinator"),
            ("alice2", "alice", "p", "coordinator"),
            ("bob", "bob", "p", "member"),
            ("other", "alice", "q", "member"),
        ] {
            db.execute(
                "INSERT OR IGNORE INTO projects VALUES(?,?)",
                [project, project],
            )
            .unwrap();
            db.execute(
                "INSERT OR IGNORE INTO members VALUES(?,?,?)",
                [project, agent, role],
            )
            .unwrap();
            db.execute(
                "INSERT INTO sessions VALUES(?,?,?,?)",
                params![session, project, agent, digest(session)],
            )
            .unwrap();
        }
        Self {
            db,
            now: 1000,
            time: 1000,
        }
    }
    pub fn run(&mut self, s: &str, op: &str, args: Value) -> Result<Value> {
        let tx = self.db.transaction()?;
        let a = registry::actor(&tx, s, self.now, self.time)?;
        let v = domain(&tx, &a, op, &args)?;
        tx.commit()?;
        Ok(v)
    }
    pub fn advance(&mut self, ms: i64) {
        self.time += ms;
        self.now += ms;
    }
}
