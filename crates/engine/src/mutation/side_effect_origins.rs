//! What a value of a module can be, for the side-effect rule in
//! [`super::side_effect_calls`]: a file system module, a network client, or a
//! function whose call changes something outside the process.

use fallow_types::flag_set;

/// Packages whose calls all count as a sink: they run a command, stop a
/// process or delete files. A subpath such as `zx/core` counts too.
const SINK_PACKAGES: [&str; 11] = [
    "child_process",
    "cross-spawn",
    "del",
    "execa",
    "rimraf",
    "shelljs",
    "tinyexec",
    "trash",
    "tree-kill",
    "write-file-atomic",
    "zx",
];

/// The members of `fs`, `fs/promises` and `fs-extra` that change no file.
/// Each other member counts as a sink, so a new write method of Node.js needs
/// no change here. `open`, `openSync` and the members in
/// [`FS_READ_FILE_MEMBERS`] depend on the arguments of the call.
const FS_READ_MEMBERS: [&str; 38] = [
    "Dir",
    "Dirent",
    "Stats",
    "access",
    "accessSync",
    "close",
    "closeSync",
    "constants",
    "exists",
    "existsSync",
    "fstat",
    "fstatSync",
    "glob",
    "globSync",
    "lstat",
    "lstatSync",
    "openAsBlob",
    "opendir",
    "opendirSync",
    "pathExists",
    "pathExistsSync",
    "read",
    "readSync",
    "readdir",
    "readdirSync",
    "readlink",
    "readlinkSync",
    "readv",
    "readvSync",
    "realpath",
    "realpathSync",
    "stat",
    "statSync",
    "statfs",
    "statfsSync",
    "unwatchFile",
    "watch",
    "watchFile",
];

/// The members of `fs` and `fs-extra` that read a file, but whose options can
/// open it for a write, such as `readFileSync(path, { flag: "w+" })`.
const FS_READ_FILE_MEMBERS: [&str; 8] = [
    "ReadStream",
    "createReadStream",
    "readFile",
    "readFileSync",
    "readJSON",
    "readJSONSync",
    "readJson",
    "readJsonSync",
];

/// Packages whose value is a network client. Each call of the client or of a
/// member that no list names sends a request.
const CLIENT_PACKAGES: [&str; 10] = [
    "axios",
    "cross-fetch",
    "got",
    "ky",
    "needle",
    "node-fetch",
    "ofetch",
    "request",
    "superagent",
    "undici",
];

/// The members of a network client that give a new client and send nothing.
const CLIENT_FACTORIES: [&str; 11] = [
    "Agent",
    "Axios",
    "BalancedPool",
    "Client",
    "EnvHttpProxyAgent",
    "Pool",
    "ProxyAgent",
    "RetryAgent",
    "agent",
    "create",
    "extend",
];

/// The members of a network client that send nothing. A name that ends with
/// `Error` sends nothing either.
const CLIENT_LOCAL_MEMBERS: [&str; 25] = [
    "AxiosHeaders",
    "CancelToken",
    "FormData",
    "Headers",
    "HttpStatusCode",
    "MockAgent",
    "MockPool",
    "Request",
    "Response",
    "VERSION",
    "defaults",
    "errors",
    "formToJSON",
    "getAdapter",
    "getGlobalDispatcher",
    "getUri",
    "interceptors",
    "isCancel",
    "isRedirect",
    "mergeConfig",
    "mergeOptions",
    "setGlobalDispatcher",
    "spread",
    "stop",
    "toFormData",
];

/// The members of the network modules of Node.js that open a connection. The
/// other members, such as `http.createServer` and `http.STATUS_CODES`, do not.
const NET_SINK_MEMBERS: [&str; 5] = [
    "ClientRequest",
    "connect",
    "createConnection",
    "get",
    "request",
];

/// The members of `Deno` that change nothing outside the process. Each other
/// member counts as a sink.
const DENO_LOCAL_MEMBERS: [&str; 45] = [
    "SeekMode",
    "addSignalListener",
    "args",
    "bench",
    "build",
    "consoleSize",
    "customInspect",
    "cwd",
    "env",
    "errors",
    "execPath",
    "gid",
    "hostname",
    "inspect",
    "isatty",
    "loadavg",
    "lstat",
    "lstatSync",
    "mainModule",
    "memoryUsage",
    "networkInterfaces",
    "noColor",
    "osRelease",
    "osUptime",
    "permissions",
    "pid",
    "ppid",
    "readDir",
    "readDirSync",
    "readFile",
    "readFileSync",
    "readLink",
    "readLinkSync",
    "readTextFile",
    "readTextFileSync",
    "realPath",
    "realPathSync",
    "removeSignalListener",
    "stat",
    "statSync",
    "stderr",
    "stdin",
    "stdout",
    "test",
    "version",
];

/// The members of `process` that stop a process or change its folder.
const PROCESS_SINK_MEMBERS: [&str; 4] = ["abort", "chdir", "exit", "kill"];

/// The members of `Bun` that run a command, write a file, or reach the
/// network or a database.
const BUN_SINK_MEMBERS: [&str; 14] = [
    "$",
    "RedisClient",
    "S3Client",
    "SQL",
    "connect",
    "fetch",
    "openInEditor",
    "redis",
    "s3",
    "spawn",
    "spawnSync",
    "sql",
    "udpSocket",
    "write",
];

/// The members of a `Bun.file(path)` handle that change the file.
const BUN_FILE_SINK_MEMBERS: [&str; 4] = ["delete", "unlink", "write", "writer"];

/// Names of an injected file system, such as `this.fs` or the parameter
/// `fsp`. The module does not show where such a value comes from, so it can
/// also be plain data, such as the `server.fs.allow` list of a Vite config.
const FS_NAMES: [&str; 6] = ["fs", "fsExtra", "fsPromises", "fse", "fsp", "nodeFs"];

/// The write members of an injected file system that
/// [`DISTINCT_SINK_MEMBERS`] does not list. Each member with a `Sync` suffix
/// that does not read counts too.
const INJECTED_FS_SINK_MEMBERS: [&str; 27] = [
    "chmod",
    "chown",
    "copy",
    "cp",
    "emptyDir",
    "ensureDir",
    "ensureFile",
    "ftruncate",
    "lchown",
    "link",
    "lutimes",
    "mkdir",
    "move",
    "mv",
    "outputFile",
    "outputJson",
    "remove",
    "rename",
    "rm",
    "rmdir",
    "symlink",
    "truncate",
    "unlink",
    "utimes",
    "write",
    "writeJson",
    "writev",
];

/// Names of an injected `child_process` module.
const CHILD_PROCESS_NAMES: [&str; 2] = ["childProcess", "child_process"];

/// Member names that only file system, process and network code uses. They count on
/// every receiver, such as `host.rmSync(path)`. A name that is also common
/// elsewhere, such as `rm`, `exec` or `unlink`, is not here.
pub(super) const DISTINCT_SINK_MEMBERS: [&str; 30] = [
    "appendFile",
    "appendFileSync",
    "chmodSync",
    "chownSync",
    "copyFile",
    "copyFileSync",
    "copySync",
    "cpSync",
    "createWriteStream",
    "emptyDirSync",
    "execFile",
    "execFileSync",
    "execSync",
    "linkSync",
    "mkdirSync",
    "mkdtemp",
    "mkdtempSync",
    "moveSync",
    "outputFileSync",
    "removeSync",
    "renameSync",
    "rmSync",
    "rmdirSync",
    "sendBeacon",
    "spawnSync",
    "symlinkSync",
    "truncateSync",
    "unlinkSync",
    "writeFile",
    "writeFileSync",
];

flag_set! {
    /// What a value can be. A binding with two assignments has the origins of
    /// both.
    pub(super) struct Origins {
        /// The `fs` module, `fs.promises` or a package with the same members.
        FS,
        /// A value that has the name of a file system.
        INJECTED_FS,
        /// An `fs` function that only reads.
        FS_READ,
        /// An `fs` function that reads, unless its options hold a write flag.
        FS_READ_FILE,
        /// `fs.open` or `fs.openSync`.
        FS_OPEN,
        /// The `process` object.
        PROCESS,
        /// The `Bun` object.
        BUN,
        /// `Bun.file`.
        BUN_FILE,
        /// The result of `Bun.file(path)`.
        BUN_FILE_HANDLE,
        /// The `Deno` object.
        DENO,
        /// `globalThis`, `global`, `window` or `self`.
        GLOBAL,
        /// A network client. Its call is a sink, and so are most members.
        CLIENT,
        /// A function or a class that gives a network client.
        CLIENT_FACTORY,
        /// A network module of Node.js.
        NET,
        /// A class whose construction opens a connection, such as `WebSocket`.
        SOCKET,
        /// An open connection.
        SOCKET_HANDLE,
        /// A function whose call is a sink, or a module of such functions.
        SINK,
    }
}

/// Gives the origins of a member of one module from the member name.
type MemberOrigins = fn(&str) -> Origins;

/// The modules whose members have their own origins.
const MODULES: [(Origins, MemberOrigins); 11] = [
    (Origins::FS, Origins::fs_member),
    (Origins::INJECTED_FS, Origins::injected_fs_member),
    (Origins::PROCESS, Origins::process_member),
    (Origins::BUN, Origins::bun_member),
    (Origins::BUN_FILE_HANDLE, Origins::bun_file_member),
    (Origins::DENO, Origins::deno_member),
    (Origins::GLOBAL, Origins::of_global),
    (Origins::CLIENT, Origins::client_member),
    (Origins::NET, Origins::net_member),
    (Origins::SOCKET, Origins::socket_member),
    (Origins::SOCKET_HANDLE, Origins::socket_handle_member),
];

/// The modules that a computed member, such as `fs[name]`, can take a sink
/// from. A computed member of `process` or of the global object is usually
/// data.
const COMPUTED_SINKS: [Origins; 7] = [
    Origins::FS,
    Origins::INJECTED_FS,
    Origins::BUN,
    Origins::BUN_FILE_HANDLE,
    Origins::DENO,
    Origins::CLIENT,
    Origins::NET,
];

impl Origins {
    pub(super) fn is_empty(self) -> bool {
        self == Self::empty()
    }

    /// Whether each call of the value is a sink.
    pub(super) const fn is_sink(self) -> bool {
        self.contains(Self::SINK) || self.contains(Self::CLIENT)
    }

    /// Whether the arguments decide if a call of the value is a sink.
    pub(super) const fn depends_on_arguments(self) -> bool {
        self.contains(Self::FS_OPEN) || self.contains(Self::FS_READ_FILE)
    }

    /// The origins of the result of a call.
    pub(super) fn result(self) -> Self {
        let mut result = Self::empty();
        if self.contains(Self::BUN_FILE) {
            result.insert(Self::BUN_FILE_HANDLE);
        }
        if self.contains(Self::CLIENT_FACTORY) {
            result.insert(Self::CLIENT);
        }
        result
    }

    /// The origins of `new value(...)`.
    pub(super) fn instance(self) -> Self {
        let mut instance = self.result();
        if self.contains(Self::SOCKET) {
            instance.insert(Self::SOCKET_HANDLE);
        }
        if self.contains(Self::SINK) {
            instance.insert(Self::SINK);
        }
        instance
    }

    /// The module that an import source names.
    pub(super) fn of_module(source: &str) -> Self {
        let source = source.strip_prefix("node:").unwrap_or(source);
        match source {
            "fs" | "fs/promises" | "fs-extra" | "fs-extra/esm" | "graceful-fs" => Self::FS,
            "process" => Self::PROCESS,
            "bun" => Self::BUN,
            "http" | "http2" | "https" | "net" | "tls" => Self::NET,
            "ws" => Self::SOCKET,
            _ => {
                let package = source.split_once('/').map_or(source, |(name, _)| name);
                if SINK_PACKAGES.contains(&package) {
                    Self::SINK
                } else if CLIENT_PACKAGES.contains(&package) {
                    Self::CLIENT
                } else {
                    Self::empty()
                }
            }
        }
    }

    /// A name that no declaration in the module binds.
    pub(super) fn of_global(name: &str) -> Self {
        match name {
            "process" => Self::PROCESS,
            "Bun" => Self::BUN,
            "Deno" => Self::DENO,
            "globalThis" | "global" | "window" | "self" => Self::GLOBAL,
            "$fetch" => Self::SINK,
            "EventSource" | "WebSocket" | "WebTransport" | "XMLHttpRequest" => Self::SOCKET,
            _ => Self::of_injected_name(name),
        }
    }

    /// A parameter or a variable with a value that the module does not show.
    /// `fetch` counts only as a name of its own, because `cache.fetch(key)`
    /// is common.
    pub(super) fn of_injected_name(name: &str) -> Self {
        if name == "fetch" {
            Self::SINK
        } else {
            Self::of_injected(name)
        }
    }

    /// A value whose name shows that it is a file system module, a process
    /// module or a network client.
    pub(super) fn of_injected(name: &str) -> Self {
        let name = name.trim_start_matches(['#', '_', '$']);
        if FS_NAMES.contains(&name) {
            Self::INJECTED_FS
        } else if CHILD_PROCESS_NAMES.contains(&name) {
            Self::SINK
        } else if name == "axios" {
            Self::CLIENT
        } else {
            Self::empty()
        }
    }

    /// The member `name` of the value. `None` is a computed name, which can
    /// be each member. A member of a function, such as `rm.call`, keeps the
    /// origin of the function.
    pub(super) fn member(self, name: Option<&str>) -> Self {
        let mut member = Self::empty();
        for kept in [Self::SINK, Self::FS_READ, Self::FS_READ_FILE, Self::FS_OPEN] {
            if self.contains(kept) {
                member.insert(kept);
            }
        }
        let Some(name) = name else {
            if self.depends_on_arguments()
                || COMPUTED_SINKS
                    .into_iter()
                    .any(|module| self.contains(module))
            {
                member.insert(Self::SINK);
            }
            return member;
        };
        // `open.call(fs, path, "w")` moves the flags to another argument.
        if self.depends_on_arguments() && (name == "call" || name == "apply") {
            member.insert(Self::SINK);
        }
        for (module, member_of) in MODULES {
            if self.contains(module) {
                member.insert(member_of(name));
            }
        }
        member
    }

    fn fs_member(name: &str) -> Self {
        match name {
            "default" | "promises" => Self::FS,
            _ => Self::fs_read_member(name).unwrap_or(Self::SINK),
        }
    }

    /// A member that no list has is empty, because the value can be data.
    fn injected_fs_member(name: &str) -> Self {
        if name == "promises" {
            return Self::INJECTED_FS;
        }
        Self::fs_read_member(name).unwrap_or_else(|| {
            Self::sink_if(INJECTED_FS_SINK_MEMBERS.contains(&name) || name.ends_with("Sync"))
        })
    }

    /// A member of a file system that can read without a write.
    fn fs_read_member(name: &str) -> Option<Self> {
        if name == "open" || name == "openSync" {
            Some(Self::FS_OPEN)
        } else if FS_READ_FILE_MEMBERS.contains(&name) {
            Some(Self::FS_READ_FILE)
        } else {
            FS_READ_MEMBERS.contains(&name).then_some(Self::FS_READ)
        }
    }

    fn process_member(name: &str) -> Self {
        match name {
            "default" => Self::PROCESS,
            name => Self::sink_if(PROCESS_SINK_MEMBERS.contains(&name)),
        }
    }

    fn bun_member(name: &str) -> Self {
        match name {
            "default" => Self::BUN,
            "file" => Self::BUN_FILE,
            name => Self::sink_if(BUN_SINK_MEMBERS.contains(&name)),
        }
    }

    fn bun_file_member(name: &str) -> Self {
        Self::sink_if(BUN_FILE_SINK_MEMBERS.contains(&name))
    }

    fn deno_member(name: &str) -> Self {
        Self::sink_if(!DENO_LOCAL_MEMBERS.contains(&name))
    }

    fn client_member(name: &str) -> Self {
        match name {
            "default" => Self::CLIENT,
            name if CLIENT_FACTORIES.contains(&name) => Self::CLIENT_FACTORY,
            name => {
                Self::sink_if(!(CLIENT_LOCAL_MEMBERS.contains(&name) || name.ends_with("Error")))
            }
        }
    }

    fn net_member(name: &str) -> Self {
        match name {
            "default" => Self::NET,
            name => Self::sink_if(NET_SINK_MEMBERS.contains(&name)),
        }
    }

    fn socket_member(name: &str) -> Self {
        if name == "default" || name == "WebSocket" {
            Self::SOCKET
        } else {
            Self::empty()
        }
    }

    fn socket_handle_member(name: &str) -> Self {
        Self::sink_if(name == "send")
    }

    fn sink_if(sink: bool) -> Self {
        if sink { Self::SINK } else { Self::empty() }
    }
}
