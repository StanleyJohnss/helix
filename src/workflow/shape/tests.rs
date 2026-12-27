use super::*;

#[test]
fn shapes_keep_the_work_and_drop_the_values() {
    for (command, shape) in [
        (
            "cd /Users/a/orbit && cargo test --workspace -- --nocapture 2>&1 | tail -40",
            "cargo test --workspace --nocapture | tail …",
        ),
        ("git -C ../x log --oneline -5", "git log --oneline …"),
        (
            "API_TOKEN=sk-live-abc123 curl -H 'Authorization: Bearer abc' https://x.test/v1?key=9",
            "curl -H …",
        ),
        (
            "mysql -phunter2 --password=hunter2 -u root mydb",
            "mysql --password -u …",
        ),
        (
            "echo hunter\nrg -n \"secret token\" src/ | head",
            "rg -n … | head",
        ),
        (
            "python3 - <<'EOF'\nimport json, sys\nfrom pathlib import Path\nprint('pw')\nEOF",
            "python3 … <<script (imports json,pathlib,sys)",
        ),
        (
            "python3 tools/report.py --since 2026-01-01",
            "python3 report.py --since …",
        ),
        ("printf 'a\nb hunter2\n' > f; wc -l f", "wc -l …"),
        (
            "git commit -m \"Fix login\n\nThe password was hunter2\"",
            "git commit -m …",
        ),
        (
            "sudo timeout 5 ./scripts/build.sh --release",
            "build.sh --release",
        ),
        ("grep -rn пароль /Users/кто", "grep -rn …"),
    ] {
        assert_eq!(bash(command), shape, "{command}");
    }
}

#[test]
fn code_is_grouped_by_what_it_calls() {
    assert_eq!(
        code("const a = bash('cargo test -q 2>&1'); patch(diff); tool(\"memory\", {op:'index'})"),
        "code: bash(cargo test -q), patch, tool(memory)"
    );
    assert_eq!(code("return 1+1"), "code: script");
    assert_eq!(code("print('é'); é(1)"), "code: script");
}

const MARKER: &str = "zzmarker";

/// Where a value can sit. `M` stands for it.
const PLACES: [&str; 95] = [
    "{p} M",
    "{p} a b M",
    "{p} -x M",
    "{p} --flag M",
    "{p} --flag=M",
    "{p} -x=M",
    "{p} -pM",
    "{p} -u bob -p M",
    "{p} --password M",
    "{p} --password -M",
    "{p} --token --M",
    "{p} --otp M",
    "{p} --token M sub",
    "{p} --password=M",
    "{p} 'M'",
    "{p} \"M\"",
    "{p} $'it\\'s\nM x\ny'",
    "{p} \"a\nM\nb\"",
    "{p} 'open\nM",
    "{p} \"open\nM",
    "{p} $(echo\nM\n)",
    "{p} $(open\nM",
    "{p} (M)",
    "{p} (open\nM",
    "{p} { M; }",
    "{p} {\nM",
    "{p} `open\nM",
    "{p} \"$(cat <<'EOF'\nFix \"login\" (M)\nM now)\nEOF\n)\"",
    "X=$(cat <<'EOF'\nM\nanother line\nEOF\n)\n{p} x",
    "KEYS=(M M); {p} x",
    "KEYS=(\nM\n); {p} x",
    "{p} ${X-M}",
    "{p} ${X:-\"}\nM\"}",
    "{p} <<EOF\nM\nEOF\n{p} z",
    "{p} <<-END\n\tM\n\tEND",
    "{p} <<EOF\nM",
    "{p} <<< M",
    "{p} > M",
    "{p} 2>>M x",
    "{p} < M",
    "{p} # M",
    "{p} \\\n M",
    "{p} a?b=1&M",
    "https_proxy=http://u:M@h {p}",
    "export T=M; {p}",
    "echo M | {p} x",
    "printf M && {p}",
    "sudo -u M {p}",
    "sudo -uroot {p} M",
    "timeout -s M 5 {p}",
    "nice -n M {p}",
    "env -u M {p}",
    "case x in M) {p} M;; esac",
    "for a in M; do {p} M; done",
    "if {p} M; then {p} M; fi",
    "{p} $(case x in a) M;; esac) M",
    "f() { {p} M; }; f M",
    "{p} \\\r\nM",
    "{p} \\\r\n -p \\\r\n M",
    "{p} \"${X:-it's}\" \"M'\"",
    "{p} \"${X:-it's}\nM\"",
    "({p} M)",
    "(cd a && {p} M)",
    "({p} 'M')",
    "(\n{p} $(\nM\n))",
    "{p} $((1<<2)) M",
    "{p} $((cat <<E) )\nM\nE",
    "for a in M; do ({p} M); done",
    "while {p} M; do {p} M; done",
    "python3 {p} <<EOF\nimport os\nfrom M with love\nimport M now\nEOF",
    "cat <<EOF\nimport M\nEOF\n{p}; python3 x.py",
    "python3 -m M {p}",
    "python3 -u M",
    "bash -x M",
    "docker compose -f M up; {p}",
    "npm --prefix M run M",
    "pnpm --filter=M test M",
    "make -j M build",
    "then {p} M",
    "python3 <<EOF\nx = '''\nimport M\n'''\nEOF\n{p}",
    "[[ $h =~ prod|M ]] && {p}",
    "[[ -n $a && (M == $a) ]]; {p}",
    "{p} ${T// #/} \"{\n}\nM\"",
    "{p} \"${X:-(don't)}\" 'b ) }\" \nM x'",
    "{p} <<\\\nEOF\nM\nEOF",
    "{p} <<'E'\"\nE\nM",
    "{p} $$'a\\' \"\nM\"",
    "bun add M.js; {p}",
    "python3 - 3<<EOF\nimport M\nEOF\n{p}",
    "python3 <<EOF < d\nimport M\nEOF\n{p}",
    "{p} -- M",
    "{p} -- --M",
    "M {p}",
    "./M {p}",
    "{p}; M --x",
];

const PROGRAMS: [&str; 24] = [
    "docker login",
    "npm login",
    "npm publish",
    "uv publish",
    "kubectl",
    "kubectl get pods",
    "curl",
    "curl https://h",
    "mysql",
    "git",
    "git checkout",
    "gh auth login",
    "cargo test",
    "python3",
    "python3 run.py",
    "bash -c",
    "ssh host",
    "psql -c",
    "security add-generic-password",
    "npm config set password",
    "kubectl create secret generic db",
    "make",
    "brew install",
    "./deploy.sh",
];

/// `text` as a JavaScript string between `quote`s.
fn literal(text: &str, quote: char) -> String {
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\\' => out.push_str("\\\\"),
            '$' if quote == '`' => out.push_str("\\$"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

#[test]
fn a_value_in_any_argument_position_never_reaches_the_shape() {
    let mut leaks = vec![];
    for place in PLACES {
        for program in PROGRAMS {
            let command = place.replace("{p}", program).replace('M', MARKER);
            let shapes = [
                bash(&command),
                code(&format!(
                    "const p='bash('; bash({})",
                    literal(&command, '\'')
                )),
                code(&format!("// it's\nbash({})", literal(&command, '"'))),
                code(&format!("await bash({})", literal(&command, '`'))),
                code(&format!(
                    "bash(`x ${{ '{MARKER}' }} ` + y); bash({}",
                    literal(&command, '\'')
                )),
            ];
            for shape in shapes {
                if shape.contains(MARKER) {
                    leaks.push(format!("{command:?} => {shape}"));
                }
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "{} leaks:\n{}",
        leaks.len(),
        leaks[..leaks.len().min(60)].join("\n")
    );
}

#[test]
fn hostile_commands_keep_their_values() {
    for command in [
        "docker login -u bob -p zzmarker registry.test",
        "KEYS=(zzmarker abc123); run",
        "SECRET=$(cat <<'EOF'\nzzmarker\nEOF\n)\ncurl x",
        "git commit -m \"$(cat <<'EOF'\nSay \"why\" (zzmarker)\nzzmarker\nEOF\n)\"",
        "gh pr create --body \"$(cat <<'EOF'\nUse `x` and \"y\"\nzzmarker\nEOF\n)\"",
        "x=$(ls;# )\nzzmarker\n)",
        "x=$(ls #)\nzzmarker\n)",
        "x=$((1<<2))\ny=$(\nzzmarker\n)",
        "curl https://u:zzmarker@x.test/a?b=1&zzmarker",
        "git push https://bob:zzmarker@x.test/r.git",
        "echo zzmarker | docker login --password-stdin",
        "cat > .env <<EOF\nA=zzmarker\nEOF\ncurl z",
        "cat <<\"E F\"\nzzmarker\nE F",
        "python3 -c \"\nx='it''s'\nzzmarker\"",
        "cat file \\\n && mysql -pzzmarker",
        "printf %s $'it\\'s\\nzzmarker x\\ny'",
        "kubectl create secret generic db --from-literal=password=zzmarker",
        "security add-generic-password -a me -s x -w zzmarker",
        "coproc { zzmarker; }\n) zzmarker",
    ] {
        let shape = bash(command);
        assert!(!shape.contains("zzmarker"), "{command:?} => {shape}");
    }
    assert!(!code("bash('X=$(cat <<EOF\\nzzmarker\\nEOF\\n)')").contains("zzmarker"));
}

#[test]
fn interpreter_options_keep_the_script_apart() {
    for (command, shape) in [
        ("python3 -B tools/a.py", "python3 -B a.py"),
        ("python3 -u a.py --x", "python3 -u a.py --x"),
        ("python3 -uB a.py", "python3 -u a.py"),
        ("bash -x build.sh", "bash -x build.sh"),
        ("bash -eux build.sh", "bash build.sh …"),
        ("sh -e -u run.sh", "sh -e -u run.sh"),
        ("node --no-warnings x.mjs", "node --no-warnings x.mjs"),
        ("python3 -c x.py", "python3 -c …"),
        ("python3 -W x.py", "python3 -W …"),
        ("python3 a.py -u bob", "python3 a.py -u …"),
    ] {
        assert_eq!(bash(command), shape, "{command}");
    }
}

#[test]
fn only_python_code_names_its_imports() {
    for (command, shape) in [
        (
            "cat > mail.txt <<EOF\nDear Bob\nfrom hunter2 with love\nimport hunter3 now\nEOF\npython3 send.py",
            "cat ; python3 send.py <<script",
        ),
        (
            "python3 send.py <<EOF\nimport hunter2\nEOF",
            "python3 send.py <<script",
        ),
        (
            "python3 <<EOF\n\"\"\"\nimport hunter2\n\"\"\"\nEOF",
            "python3 <<script",
        ),
        (
            "python3 <<EOF\nx = \'\'\'\nimport hunter2\n\'\'\'\nEOF",
            "python3 <<script",
        ),
        (
            "python3 - <<EOF\n# tidy\n\nimport os, sys as s\nfrom a.b import (c)\nfrom hunter2 with love\nimport hunter3\nEOF",
            "python3 … <<script (imports a.b,os,sys)",
        ),
        (
            "python3 <<EOF\nimport hunter2 now\nimport hunter3\nEOF",
            "python3 <<script",
        ),
    ] {
        assert_eq!(bash(command), shape, "{command:?}");
    }
}

#[test]
fn line_ends_quotes_and_arithmetic_neither_leak_nor_hide() {
    for command in [
        "docker login \\\r\n -p \\\r\n zzmarker",
        "cat <<EOF\r\nzzmarker\r\nEOF\r\nls",
        "echo \"${X:-it\'s}\" \"zzmarker\'\"",
        "git commit -m \"${X:-it\'s}\" \"\nzzmarker \'\"",
        "x=\"${X:-{it\'s}}\"\n\"\nzzmarker\n\'",
        "x=$((cat <<EOF) )\nzzmarker\nEOF",
        "x=$((cat <<EOF\nzzmarker\nEOF\n))",
        "(\nzzmarker",
        "(cd a && zzmarker",
        "f () ( x )\ny=(\nzzmarker\n)",
    ] {
        let shape = bash(command);
        assert!(!shape.contains("zzmarker"), "{command:?} => {shape}");
    }
    for command in [
        "echo $((1<<2)); cargo test",
        "((x<<=1))\ncargo test",
        "echo \"$((1<<2))\"\ncargo test",
        "x=$(( (1<<2) + 1 ))\ncargo test",
    ] {
        let shape = bash(command);
        assert!(shape.ends_with("cargo test"), "{command:?} => {shape}");
    }
}

#[test]
fn inner_commands_and_subcommands_show() {
    for (command, shape) in [
        ("(cd web && npm test)", "npm test"),
        ("(cargo build) && cargo test", "cargo build && cargo test"),
        ("for f in a b; do wc -l \"$f\"; done", "wc -l …"),
        ("while read x; do git log; done", "read … ; git log"),
        (
            "if cargo check; then cargo test; else make build; fi",
            "cargo check ; cargo test ; make build",
        ),
        ("python3 -m pytest -q tests", "python3 -m pytest -q …"),
        ("python3 -m json.tool x.json", "python3 -m json.tool …"),
        ("python3 -m http.server 80", "python3 -m http.server …"),
        ("python3 -m venv .venv", "python3 -m venv …"),
        ("python -m pip install requests", "python -m pip install …"),
        ("python3 -m unittest", "python3 -m unittest"),
        ("python3 -m acme.secret", "python3 -m …"),
        ("docker compose -f x.yml up", "docker compose up"),
        ("npm --prefix web run build", "npm run build"),
        ("pnpm --filter web test", "pnpm test"),
        ("make -j8 build", "make build"),
        ("make -j 8 build", "make build"),
    ] {
        assert_eq!(bash(command), shape, "{command}");
    }
}

/// With the marker installed, only the parsing keeps it out.
#[test]
fn parsing_alone_keeps_the_value() {
    for command in [
        "[[ $host =~ prod|zzmarker ]] && ls",
        "[[ -n $a && (zzmarker == $a) ]]",
        "[[ $a == \"]]\" || zzmarker ]]",
        "[[ x\nzzmarker",
        "curl -H ${T// #/} -d \"{\n  \\\"a\\\": 1\n}\nzzmarker tail\"",
        "git commit -m \"${M:-(don't)}\" -m 'b ) }\" \nzzmarker x'",
        "echo ${M:-(x} \"\nzzmarker\"",
        "cat <<\\\nEOF\nzzmarker\nEOF",
        "echo <<'E'\"\nE\nzzmarker",
        "cat <<\"\"\nx\n\nzzmarker",
        "cat <<E$X\nE$X\nzzmarker",
        "echo $$'a\\' \"\nzzmarker\"",
        "x=$(echo $$'a\\'); echo \"\nzzmarker\"",
        "bun add zzmarker.js",
        "bun install zzmarker.js",
        "bun remove zzmarker.js",
        "python3 - 3<<EOF\nimport zzmarker\nEOF",
        "python3 <<EOF < d\nimport zzmarker\nEOF",
        "python3 <<EOF <<<x\nimport zzmarker\nEOF",
        "grep -- zzmarker f",
        "mytool -- --zzmarker",
        "npm run x -- --zzmarker",
        "python3 -- zzmarker.py",
        "cargo test -- zzmarker",
    ] {
        let shape = bash(command);
        assert!(!shape.contains("zzmarker"), "{command:?} => {shape}");
    }
    for script in [
        "bash('echo \\x27a\\nzzmarker b\\x27')",
        "bash('echo \\u0027a\\nzzmarker b\\u0027')",
        "bash('echo \\47a\\nzzmarker b\\47')",
        "bash(`docker login \\\r\n-p \\\r\nzzmarker`)",
    ] {
        let shape = code(script);
        assert!(!shape.contains("zzmarker"), "{script:?} => {shape}");
    }
    assert_eq!(bash("bun run build.js"), "bun run build.js");
    assert_eq!(
        bash("cargo test -- --nocapture x"),
        "cargo test --nocapture …"
    );
    assert_eq!(bash("[[ -f x ]] && cargo test"), "[[ … && cargo test");
}

#[test]
fn only_known_or_installed_programs_are_named() {
    let mut shapes = Shapes::new(["mytool".to_owned()].into());
    assert_eq!(shapes.bash("mytool --fast x"), "mytool --fast …");
    assert_eq!(
        shapes.bash("cargo test && zzmarker --token x"),
        "cargo test && …1"
    );
    assert_eq!(shapes.bash("./bin/zzmarker a"), "…1");
    assert_eq!(shapes.bash("zzother"), "…2");
    assert_eq!(shapes.bash("./scripts/zzmarker.sh a"), "zzmarker.sh …");
    assert_eq!(shapes.bash("/usr/bin/grep x"), "grep …");
    assert_eq!(shapes.code("bash('zzother -x')"), "code: bash(…2)");
    assert!(anonymous("… | …"));
    assert!(!anonymous("…1 | …"));
}

/// Nothing installed: only the common programs are named.
fn bash(command: &str) -> String {
    Shapes::new(HashSet::new()).bash(command)
}

fn code(script: &str) -> String {
    Shapes::new(HashSet::new()).code(script)
}

#[test]
fn what_is_not_certain_stays_hidden() {
    for command in [
        "echo ${X%%{*}\ncat <<EOF\n}\n./zzmarker.py x\nEOF",
        "echo ${X%%{}\ncat <<EOF\n}\n./zzmarker.py x\nEOF",
        "grep [[ <<'E' ]]\n./zzmarker.py\nE",
        "[[ a <<'E' ]]\n./zzmarker.py\nE",
        "cat <<'E' ${X:-a\nE\nb}\n./zzmarker.py x\nE",
        "cat <<\\E\n./zzmarker.py\nE",
        "cat <<\\\nE\n./zzmarker.py\nE",
    ] {
        let shape = bash(command);
        assert!(!shape.contains("zzmarker"), "{command:?} => {shape}");
    }
    assert_eq!(bash("echo ${X:-{}} && cargo test"), "cargo test");
    assert_eq!(
        bash("if [[ -f x ]]; then cargo test; fi"),
        "[[ … ; cargo test"
    );
    assert_eq!(
        bash("cat <<\\EOF\nx\nEOF\ncargo test"),
        "cat ; cargo test <<script"
    );
    for script in [
        "x.replace(/\"/g,''); const t=\"bash('./zzmarker.py x')\"",
        "const a = /'/; const t='bash(\"./zzmarker.py x\")'",
        "`${x.replace(/`/g,'')}`; const t=\"bash('./zzmarker.py x')\"",
    ] {
        let shape = code(script);
        assert!(!shape.contains("zzmarker"), "{script:?} => {shape}");
    }
    assert_eq!(code("const n = a.length / 2; bash('ls')"), "code: bash(ls)");
    assert_eq!(
        code("tool('jobs'); tool('zzmarker'); tool(name)"),
        "code: tool(jobs), tool(…)"
    );
    for shape in [
        "… <<script",
        "… ; … <<script …",
        "code: bash(…)",
        "code: bash(… <<script), tool(…)",
        "code: script",
        "shell",
    ] {
        assert!(anonymous(shape), "{shape}");
    }
    for shape in [
        "code: patch",
        "code: bash(…1)",
        "python3 <<script",
        "cargo test",
    ] {
        assert!(!anonymous(shape), "{shape}");
    }
}

#[test]
fn wrappers_and_options_keep_the_command() {
    for (command, shape) in [
        ("sudo -u x psql -c \"x\"", "psql -c …"),
        ("sudo -Eu postgres psql", "psql"),
        ("timeout -s KILL 5 cargo test", "cargo test"),
        ("nice -n 10 cargo build", "cargo build"),
        ("cargo -q test -p web", "cargo test -p …"),
        ("kubectl -n prod get pods", "kubectl get pods"),
        ("npm run build", "npm run build"),
        ("git stash pop", "git stash pop"),
        ("cargo test 2>&1 > log.txt", "cargo test"),
        ("make build", "make build"),
        ("git checkout acme-merger-secret", "git checkout …"),
        ("npm config set password hunterpass", "npm config set …"),
    ] {
        assert_eq!(bash(command), shape, "{command}");
    }
}
