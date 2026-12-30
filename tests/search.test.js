import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

let browser;
before(async () => {
  browser = await chromium.launch({
    channel: process.env.BROWSER_CHANNEL || "msedge",
    headless: true,
    timeout: 15000,
  });
});
after(async () => browser?.close());

const webSearch = (query) => [`在必应搜索“${query}”`, `在 ChatGPT 搜索“${query}”`];

// Serve the actual UI without a network server. All OS actions and disk reads
// are intercepted so these tests never launch an app or inspect user files.
async function launcher(t, { delayScan = false, shortcut = {}, status = /共 \d+ 个应用/ } = {}) {
  const page = await browser.newPage({ viewport: { width: 640, height: 450 } });
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await page.route("**/*", (route) => {
    const { hostname, pathname } = new URL(route.request().url());
    // The browser's own PDF viewer has scripts, too.
    if (hostname !== "launcher.test" || !/^\/(?:index\.html|styles\.css|(?:js\/)?[\w-]+\.js)$/.test(pathname)) {
      return route.abort();
    }
    return route.fulfill({ path: fileURLToPath(new URL("../src" + pathname, import.meta.url)) });
  });
  await page.clock.install({ time: new Date("2025-01-01T00:00:00Z") });
  await page.clock.pauseAt(new Date("2025-01-01T00:01:00Z"));
  await page.addInitScript(([delayScan, shortcut]) => {
    window.shortcut = shortcut;
    window.calls = [];
    window.pending = [];
    window.listeners = {};
    window.iconPaths = {};
    window.iconFiles = {};
    const invoke = async (cmd, args) => {
      calls.push({ cmd, ...args });
      if (window.failures?.[cmd]) throw window.failures[cmd];
      if (cmd === "get_settings") return { web_engines: { g: "https://example.org/?q={}" } };
      if (cmd === "shortcut_status") return window.shortcut;
      if (cmd === "glass_backend") return "native";
      if (cmd === "scan_apps") {
        return delayScan ? new Promise((resolve) => { window.finishScan = resolve; }) : [];
      }
      if (cmd === "search_apps") {
        if (args.query === "slow") {
          return new Promise((resolve) => pending.push(resolve));
        }
        const names = {
          w: ["微信", "微信助手", "WPS"],
          wx: ["微信", "微信助手"],
          "g hub": ["Logitech G HUB", "Big Hub"],
          "f lux": ["F lux"],
        }[args.query];
        if (names) {
          return names.map((name) => ({ name, path: name + ".lnk", target: window.targets?.[name] ?? name, icon_path: iconPaths[name] }));
        }
        return [];
      }
      if (cmd === "expand_variables") return args.text.replace(/%appdata%/i, "C:\\Users\\me\\AppData\\Roaming");
      if (cmd === "open_file") return window.answers?.shift() ?? true;
      if (["search_files", "list_directory", "read_preview_bytes"].includes(cmd)) {
        const answer = await new Promise((resolve) => pending.push(resolve));
        const whole = cmd !== "read_preview_bytes" && Array.isArray(answer);
        return whole ? { files: answer, complete: true } : answer;
      }
      if (cmd === "get_file_preview") {
        if (window.previews?.[args.path]) return window.previews[args.path];
        const media = /\.(wav|wma)$/.test(args.path);
        if (media) return { file_type: "audio", content: "asset" };
        return args.path.endsWith(".pdf")
          ? { file_type: "pdf", content: "blob" }
          : { file_type: "text", content: "Text of " + args.path };
      }
      return {};
    };
    window.__TAURI__ = {
      core: { invoke, convertFileSrc: (path) => iconFiles[path] ?? null },
      window: { getCurrentWindow: () => ({ hide: () => invoke("hide") }) },
      event: { listen: async (name, cb) => {
        const other = listeners[name];
        listeners[name] = other ? (event) => { other(event); cb(event); } : cb;
      } },
    };
  }, [delayScan, shortcut]);
  // The first page also waits for Edge itself, which takes long on a busy machine.
  await page.goto("https://launcher.test/index.html", { timeout: 30_000 });
  if (delayScan) {
    await page.waitForFunction(() => typeof window.finishScan === "function");
  } else {
    await page.locator("#footer-status").filter({ hasText: status }).waitFor({ state: "attached" });
  }
  return {
    page,
    input: page.locator("#search-input"),
    titles: () => page.locator(".result-title").allTextContents(),
    calls: (name) => page.evaluate((cmd) => calls.filter((c) => c.cmd === cmd), name),
    resolve: (value, index = 0) => page.evaluate(([data, i]) => pending.splice(i, 1)[0](data), [value, index]),
  };
}

const pickTheme = (page, theme) => page.locator(`#theme-select [value="${theme}"]`).check();

const file = (name) => ({ name, path: "C:\\" + name, extension: name.split(".").pop() });

test("apps are selectable before disk I/O; late files preserve selection and DOM", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  await input.fill("wx");
  assert.deepEqual(await titles(), ["微信", "微信助手"]);
  assert.deepEqual(await calls("search_apps"), [{ cmd: "search_apps", query: "wx", limit: 7 }]);
  await input.press("ArrowDown");
  await page.evaluate(() => { window.selected = document.querySelector(".selected"); });
  await page.clock.runFor(179);
  assert.equal((await calls("search_files")).length, 0);
  await page.clock.runFor(1);
  await resolve([file("wx.txt")]);
  assert.equal(await page.evaluate(() => selected === document.querySelector(".selected")), true);
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-1");
  assert.equal((await titles())[2], "wx.txt");
  await input.press("Enter");
  assert.equal((await calls("launch_app"))[0].path, "微信助手.lnk");
});

test("the browser menu only opens where there is text to copy or paste", async (t) => {
  const { page, input } = await launcher(t);
  const opens = (selector) => page.evaluate((selector) =>
    document.querySelector(selector).dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
    ), selector);
  await input.fill("wx");
  assert.equal(await opens(".result-item"), false);
  assert.equal(await opens(".footer"), false);
  assert.equal(await opens("#search-input"), true);
});

test("copying from the preview takes nothing else along", async (t) => {
  for (const by of ["keyboard", "mouse"]) {
    const { page, input, resolve } = await launcher(t);
    await input.fill("C:\\");
    await page.clock.runFor(180);
    await resolve([file("a.txt")]);
    await page.clock.runFor(80);
    const text = page.locator(".preview-text");
    const menuOpens = () => text.evaluate((element) => element.dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
    ));
    await text.click();
    assert.equal(await menuOpens(), false, "nothing to copy: only reload and print");
    if (by === "keyboard") {
      await page.keyboard.press("Control+a");
      assert.equal(await menuOpens(), true);
    } else {
      // Up and out of the preview, as easily happens in its first line.
      const from = await text.boundingBox();
      const row = await page.locator(".result-title").boundingBox();
      await page.mouse.move(from.x + 60, from.y + 14);
      await page.mouse.down();
      await page.mouse.move(from.x + 10, from.y + 14, { steps: 5 });
      await page.mouse.move(row.x + 2, row.y + 2, { steps: 5 });
      await page.mouse.up();
    }
    await page.keyboard.press("Control+c");
    await input.fill("");
    await page.keyboard.press("Control+v");
    const copied = (await input.inputValue()).trim();
    assert.ok(copied && "Text of C:\\a.txt".includes(copied), copied);
  }
});

test("Enter on a matching app bypasses the inline scan", async (t) => {
  const { page, input, calls } = await launcher(t);
  await input.fill("wx");
  await input.press("Enter");
  await page.clock.runFor(500);
  assert.equal((await calls("search_files")).length, 0);
  assert.equal((await calls("launch_app"))[0].path, "微信.lnk");
  // The launcher is gone before the settings file is written.
  const order = await page.evaluate(() =>
    window.calls.map((c) => c.cmd).filter((cmd) => ["launch_app", "hide", "bump_recent_app"].includes(cmd)));
  assert.deepEqual(order, ["launch_app", "hide", "bump_recent_app"]);
});

test("pasted paths and addresses are understood", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  const listed = async (query) => {
    await input.fill(query);
    await page.clock.runFor(180);
    await resolve([]);
    const { path, searchTerm } = (await calls("list_directory")).at(-1);
    return [path, searchTerm];
  };
  assert.deepEqual(await listed('"C:\\My Files\\a b.txt"'), ["C:\\My Files\\", "a b.txt"]);
  assert.deepEqual(await listed("%appdata%"), ["C:\\Users\\me\\AppData\\Roaming\\", ""]);
  assert.deepEqual(await listed("%APPDATA%\\Code"), ["C:\\Users\\me\\AppData\\Roaming\\", "Code"]);
  // With what comes along when a path is copied: blanks, an invisible mark from
  // the security properties, and the link that a browser makes of it.
  for (const copied of [
    "D:\\资料\\a b.pdf  ",
    "\u202aD:\\资料\\a b.pdf",
    '"D:\\资料\\a b.pdf" ',
    "file:///D:/%E8%B5%84%E6%96%99/a%20b.pdf#page=2",
  ]) {
    assert.deepEqual(await listed(copied), ["D:\\资料\\", "a b.pdf"], copied);
  }
  assert.deepEqual(await listed("file:///D:/100%.txt"), ["D:\\", "100%.txt"]);
  assert.deepEqual(await listed("%appdata% "), ["C:\\Users\\me\\AppData\\Roaming\\", ""]);

  await input.fill("https://example.org/a?b=1");
  assert.deepEqual(await titles(), ["打开 https://example.org/a?b=1"]);
  await input.press("Enter");
  assert.equal((await calls("open_search"))[0].url, "https://example.org/a?b=1");

  // Files first; a bare address comes before the web search.
  await input.fill("github.com/tauri");
  await page.clock.runFor(180);
  await resolve([]);
  assert.deepEqual(await titles(), ["打开 github.com/tauri", ...webSearch("github.com/tauri")]);
  await input.fill("notes.md");
  await page.clock.runFor(180);
  await resolve([]);
  assert.deepEqual(await titles(), webSearch("notes.md"));
});

test("the web search can also go to ChatGPT", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  await input.fill("未找到 & more");
  await page.clock.runFor(180);
  await resolve([]);
  assert.deepEqual(await titles(), webSearch("未找到 & more"));
  await input.press("ArrowDown");
  await input.press("Enter");
  assert.equal(
    (await calls("open_search")).at(-1).url,
    "https://chatgpt.com/?hints=search&q=" + encodeURIComponent("未找到 & more"),
  );
});

test("Ctrl+Enter asks ChatGPT and Alt+Enter Bing, also when an app is found", async (t) => {
  const { page, input, calls } = await launcher(t);
  const chatgpt = "https://chatgpt.com/?hints=search&q=";
  const bing = "https://www.bing.com/search?q=";
  const last = async () => (await calls("open_search")).at(-1)?.url;
  await input.press("Control+Enter"); // Nothing typed, nothing to ask.
  assert.equal(await last(), undefined);
  await input.fill("wx");
  assert.match(await page.locator("#footer-hints").textContent(), /Ctrl\+EnterChatGPT/);
  await input.press("Control+Enter");
  assert.equal(await last(), chatgpt + "wx");
  assert.equal(await input.inputValue(), "");
  // It does not wait for the files, and a prefix is not part of the question.
  for (const [typed, key, url] of [
    ["天气 & more", "Alt+Enter", bing + encodeURIComponent("天气 & more")],
    ["g 天气", "Control+Enter", chatgpt + encodeURIComponent("天气")],
    ["f 天气", "Alt+Enter", bing + encodeURIComponent("天气")],
    ["best film", "Control+Enter", chatgpt + "best%20film"],
  ]) {
    await input.fill(typed);
    await input.press(key);
    assert.equal(await last(), url);
  }
  assert.deepEqual(await calls("launch_app"), []);
});

test("the address of a router or a local server opens, without https", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  const typed = async (query) => {
    await input.fill(query);
    await page.clock.runFor(180);
    await resolve([]);
    return (await titles())[0];
  };
  for (const address of ["192.168.1.1", "10.0.0.1:8080/admin", "localhost:3000"]) {
    assert.equal(await typed(address), `打开 ${address}`);
    await input.press("Enter");
    assert.equal((await calls("open_search")).at(-1).url, `http://${address}`);
  }
  for (const other of ["1.2.3", "1.2.3.4.5", "300.1.1.1", "localhosts"]) {
    assert.equal(await typed(other), `在必应搜索“${other}”`);
  }
});

test("the link in a copied text opens, and the text can be searched for", async (t) => {
  const { input, titles, calls } = await launcher(t);
  for (const [text, link] of [
    ["https://pan.baidu.com/s/1a-b?pwd=abcd 提取码: abcd", "https://pan.baidu.com/s/1a-b?pwd=abcd"],
    ["链接：https://pan.baidu.com/s/1a，提取码：abcd", "https://pan.baidu.com/s/1a"],
    ["【标题-哔哩哔哩】 https://b23.tv/abc", "https://b23.tv/abc"],
    ["看这里 https://example.org/a.html。", "https://example.org/a.html"],
  ]) {
    await input.fill(text);
    assert.deepEqual(await titles(), [`打开 ${link}`, ...webSearch(text)]);
    await input.press("Enter");
    assert.equal((await calls("open_search")).at(-1).url, link);
  }
  assert.equal((await calls("search_files")).length, 0);
  // A search prefix still searches.
  await input.fill("g https://example.org/a");
  assert.deepEqual(await titles(), ["在 Google 搜索“https://example.org/a”"]);
});

test("an address is opened, not searched for, and its row says so", async (t) => {
  const { page, input, resolve } = await launcher(t);
  const shown = async () => [
    await page.locator(".result-item.selected .result-action").textContent(),
    (await page.locator("#footer-hints").textContent()).match(/Enter(..)/)[1],
  ];
  await input.fill("g cats");
  assert.deepEqual(await shown(), ["↵ 搜索", "搜索"]);
  await input.fill("https://example.org/");
  assert.deepEqual(await shown(), ["↵ 打开", "打开"]);
  await input.fill("D:\\Foo\\");
  await page.clock.runFor(180);
  await resolve([{ name: "..", path: "D:\\", is_dir: true }]);
  await page.locator(".result-title", { hasText: "返回上级目录" }).waitFor();
  assert.deepEqual(await shown(), ["↵ 返回", "返回"]);
});

test("a folder that cannot be listed is opened by its real path", async (t) => {
  const { page, input, titles, calls } = await launcher(t);
  await page.evaluate(() => { window.failures = { list_directory: "没有权限" }; });
  for (const query of ['"C:\\Users\\me\\AppData\\Roaming\\"', "%appdata%"]) {
    await input.fill(query);
    await page.clock.runFor(180);
    await page.locator(".result-title", { hasText: "打开文件夹" }).waitFor();
    assert.deepEqual(await titles(), ["打开文件夹“C:\\Users\\me\\AppData\\Roaming\\”"], query);
    await input.press("Enter");
  }
  assert.deepEqual((await calls("open_folder")).map((c) => c.path), Array(2).fill("C:\\Users\\me\\AppData\\Roaming\\"));
});

test("a drive that was not ready is looked at again at the next summon", async (t) => {
  const { page, input, titles, resolve } = await launcher(t);
  const hideAndSummon = () => page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await page.evaluate(() => { window.failures = { list_directory: "没有这个文件夹" }; });
  await input.fill("E:\\");
  await page.clock.runFor(180);
  const failed = page.locator(".result-title", { hasText: "打开文件夹“E:\\”" });
  await failed.waitFor();
  await hideAndSummon();
  assert.deepEqual(await titles(), ["打开文件夹“E:\\”"]);
  await page.evaluate(() => { window.failures = {}; });
  await hideAndSummon();
  await page.waitForFunction(() => pending.length === 1);
  await resolve([file("photo.jpg")]);
  await failed.waitFor({ state: "detached" });
  assert.deepEqual(await titles(), ["photo.jpg"]);
});

test("a new query cancels a pending Enter even during debounce", async (t) => {
  const { input, calls, resolve, titles, page } = await launcher(t);
  await input.fill("f old");
  await input.press("Enter");
  await input.fill("find new");
  assert.equal((await calls("cancel_file_search")).length, 1);
  await resolve([file("old.txt")]);
  assert.deepEqual(await titles(), []);
  assert.deepEqual(await calls("open_file"), []);
  await page.clock.runFor(180);
  await input.press("Enter");
  assert.equal((await calls("search_files")).length, 2);
  await resolve([file("new.txt")]);
  assert.equal((await calls("open_file"))[0].path, "C:\\new.txt");
});

test("inline file result wins over web fallback; Escape cancels late actions", async (t) => {
  const { input, calls, resolve } = await launcher(t);
  await input.fill("report");
  await input.press("Enter");
  await resolve([file("report.txt")]);
  assert.equal((await calls("open_file"))[0].path, "C:\\report.txt");
  await input.fill("absent");
  await input.press("Enter");
  await input.press("Escape");
  await resolve([]);
  assert.deepEqual(await calls("open_search"), []);
});

test("IME composition, short queries and web prefixes avoid file scans", async (t) => {
  const { page, input, calls } = await launcher(t);
  await input.dispatchEvent("compositionstart");
  await input.fill("wei");
  await input.press("Enter");
  await page.clock.runFor(500);
  assert.deepEqual(await calls("search_apps"), []);
  await input.fill("微");
  await input.dispatchEvent("compositionend");
  await input.dispatchEvent("input");
  await page.clock.runFor(500);
  assert.equal((await calls("search_apps")).length, 1);
  await input.fill("g a & b");
  await input.press("Enter");
  assert.equal((await calls("open_search"))[0].url, "https://example.org/?q=a%20%26%20b");
  assert.deepEqual(await calls("search_files"), []);
});

test("Chinese punctuation works in commands, paths and addresses", async (t) => {
  const { page, input, titles, calls } = await launcher(t);
  const typed = async (text) => {
    await input.fill("");
    await page.keyboard.insertText(text);
    return input.inputValue();
  };
  assert.equal(await typed("》关机"), ">关机");
  assert.deepEqual(await titles(), ["关闭计算机"]);
  assert.equal(await typed("C："), "C:");
  await page.keyboard.insertText("、");
  assert.equal(await input.inputValue(), "C:\\");
  await page.keyboard.insertText("文档");
  await page.keyboard.insertText("、");
  assert.equal(await input.inputValue(), "C:\\文档\\");
  // But not in the name of a file.
  for (const part of ["一", "、", "总结"]) await page.keyboard.insertText(part);
  await page.clock.runFor(180);
  assert.deepEqual(
    (await calls("list_directory")).at(-1),
    { cmd: "list_directory", path: "C:\\文档\\", searchTerm: "一、总结" },
  );
  await typed("C:\\第一章、二");
  await input.press("Backspace");
  assert.equal(await input.inputValue(), "C:\\第一章、");
  assert.equal(await typed("baidu。com"), "baidu.com");
  assert.equal(await typed("你好。world"), "你好。world");

  // The caret stays where it was.
  await input.fill("关机");
  await input.press("Home");
  await page.keyboard.insertText("》");
  await page.keyboard.insertText(" ");
  assert.equal(await input.inputValue(), "> 关机");
});

test("an app named like a search prefix comes before the web and file results", async (t) => {
  const { page, input, calls, titles, resolve } = await launcher(t);
  await input.fill("G  Hub");
  // "Big Hub" only contains the text inside a word.
  assert.deepEqual(await titles(), ["Logitech G HUB", "在 Google 搜索“Hub”"]);
  await input.press("Enter");
  assert.equal((await calls("launch_app"))[0].path, "Logitech G HUB.lnk");
  assert.deepEqual(await calls("open_search"), []);

  await input.fill("f lux");
  assert.deepEqual(await titles(), ["F lux"]);
  await page.clock.runFor(180);
  await resolve([file("lux.txt")]);
  assert.deepEqual(await titles(), ["F lux", "lux.txt"]);
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-0");
});

test("the shortcut file of a listed app is not listed again", async (t) => {
  const { page, input, titles, resolve } = await launcher(t);
  const shortcut = (path) => ({ name: path.split("\\").pop(), path, extension: "lnk" });
  await input.fill("wx");
  await page.clock.runFor(180);
  // The app's path in the mock is only the file name.
  await resolve([shortcut("微信.LNK"), shortcut("D:\\old\\微信.lnk"), file("wx.txt")]);
  assert.deepEqual(await titles(), ["微信", "微信助手", "微信.lnk", "wx.txt", ...webSearch("wx")]);
  // An app that is not listed keeps its file.
  await input.fill("f 微信");
  await page.clock.runFor(180);
  await resolve([shortcut("微信.lnk")]);
  assert.deepEqual(await titles(), ["微信.lnk"]);
});

test("system commands are found by what people call them", async (t) => {
  const { page, input, titles, calls } = await launcher(t);
  for (const [query, title] of [
    ["> 关机", "关闭计算机"],
    [">锁屏", "锁定屏幕"],
    ["> 睡眠", "睡眠"],
    ["> reb", "重启计算机"],
  ]) {
    await input.fill(query);
    assert.deepEqual(await titles(), [title], query);
  }
  // What starts so comes before what only contains it ("lock screen").
  await input.fill("> re");
  assert.deepEqual(await titles(), ["重启计算机", "锁定屏幕"]);
  // Without the ">" the whole word is needed.
  await input.fill("sleep");
  assert.equal(await page.locator(".result-item", { hasText: "睡眠" }).count(), 0);
  await input.fill("关机");
  assert.deepEqual(await titles(), ["关闭计算机"]);
  await input.press("Enter");
  assert.deepEqual(await titles(), ["确认关闭计算机？"]);
  // Files that arrive later leave the question alone, and it does not survive
  // hiding.
  await page.clock.runFor(180);
  await page.evaluate(() => pending.at(-1)([]));
  await page.locator(".result-item").nth(1).waitFor();
  assert.equal((await titles())[0], "确认关闭计算机？");
  await page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
    document.hasFocus = () => true;
    window.dispatchEvent(new Event("focus"));
  });
  await page.locator(".result-title", { hasText: /^关闭计算机$/ }).waitFor();
  assert.equal((await calls("execute_sys_command")).length, 0);
  await input.press("Enter");
  await input.press("Enter");
  assert.deepEqual(await calls("execute_sys_command"), [{ cmd: "execute_sys_command", command: "shutdown" }]);
});

test("an app that an update moved stays on the home page", async (t) => {
  const { page } = await launcher(t);
  const names = () => page.locator(".recent-name").allTextContents();
  await page.evaluate(() => {
    const app = (name, path) => ({ name, path, target: path });
    listeners["recent-apps"]({ payload: ["Blender 4.2.lnk"] });
    listeners["apps-updated"]({ payload: [app("画图", "Paint.lnk"), app("Blender 4.2", "Blender 4.2.lnk")] });
  });
  assert.deepEqual(await names(), ["Blender 4.2"]);
  await page.evaluate(() => {
    const app = (name, path) => ({ name, path, target: path });
    listeners["recent-apps"]({ payload: ["Blender 4.5.lnk"] });
    listeners["apps-updated"]({ payload: [app("画图", "Paint.lnk"), app("Blender 4.5", "Blender 4.5.lnk")] });
  });
  assert.deepEqual(await names(), ["Blender 4.5"]);
});

test("directory filtering keeps the drive root and ignores unrelated app refreshes", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await input.fill("C:/doc");
  await input.press("Shift+Enter");
  await page.evaluate(() => listeners["apps-updated"]({ payload: [] }));
  await resolve([file("document.txt")]);
  assert.deepEqual(await calls("list_directory"), [{ cmd: "list_directory", path: "C:\\", searchTerm: "doc" }]);
  assert.equal((await calls("show_in_folder"))[0].path, "C:\\document.txt");
});

test("Shift+Enter on the parent row opens the folder shown; a failure is told", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  const footer = page.locator("#footer-status");
  const before = await footer.textContent();
  await input.fill("D:\\Foo\\");
  await page.clock.runFor(180);
  await resolve([{ name: "..", path: "D:\\", is_dir: true }, file("a.txt")]);
  await page.locator("#footer-hints", { hasText: "打开此文件夹" }).waitFor();
  await input.press("Shift+Enter");
  assert.deepEqual(await calls("open_folder"), [{ cmd: "open_folder", path: "D:\\Foo\\" }]);
  await page.evaluate(() => { window.failures = { show_in_folder: "文件不存在" }; });
  await input.press("ArrowDown");
  await input.press("Shift+Enter");
  await footer.filter({ hasText: "没能打开：文件不存在" }).waitFor();
  // Until the user goes on, like any other failure.
  await input.fill("w");
  assert.equal(await footer.textContent(), before);
});

test("a screen reader is not made to read every file it passes", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([file("notes.txt"), file("more.txt")]);
  await page.clock.runFor(80);
  await page.getByText("Text of C:\\notes.txt").waitFor();
  // Only the row itself is announced; the text is there to go and read.
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-0");
  assert.equal(await page.locator("[aria-live] #preview-content").count(), 0);
  assert.equal(await page.getByRole("region", { name: "预览" }).count(), 1);
});

test("typing on closes neither the list nor the preview", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  const rows = page.locator(".result-item");
  const openPreview = page.locator("#preview-panel.active");
  await input.fill("f rep");
  await page.clock.runFor(180);
  await resolve([file("report.pdf")]);
  await page.clock.runFor(80);
  await resolve([1, 2, 3]);
  await page.locator("#preview-content iframe").waitFor({ state: "attached" });
  await page.evaluate(() => { window.frame = document.querySelector("iframe"); });

  await input.fill("f repo");
  await page.clock.runFor(180);
  assert.equal(await rows.count(), 1);
  assert.equal(await openPreview.count(), 1);
  await resolve([file("report.pdf")]);
  await page.clock.runFor(80);
  assert.equal(await page.evaluate(() => frame === document.querySelector("iframe")), true);
  assert.equal((await calls("read_preview_bytes")).length, 1);

  // A search that takes long says so.
  await input.fill("f report");
  await page.clock.runFor(600);
  assert.equal(await page.locator(".results-empty").textContent(), "正在搜索…");
  assert.equal(await openPreview.count(), 0);
  await resolve([]);
  await input.fill("");
  assert.equal(await rows.count(), 0);
});

test("a delayed PDF cannot replace the next file's preview", async (t) => {
  const { page, input, resolve, calls } = await launcher(t);
  await input.fill("f doc");
  await page.clock.runFor(180);
  await resolve([file("doc.pdf"), file("doc.txt")]);
  await page.clock.runFor(80);
  assert.equal((await calls("read_preview_bytes")).length, 1);
  await input.press("ArrowDown");
  await page.clock.runFor(80);
  await resolve([1, 2, 3]);
  assert.equal(await page.locator("#preview-content").textContent(), "Text of C:\\doc.txt");
  assert.equal(await page.locator("iframe").count(), 0);
});

test("a folder's preview says how many entries it leaves out", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await page.evaluate(() => {
    const content = "📁 图\n📄 a.txt\n… 另有 3 项未显示";
    window.previews = { "C:\\big": { file_type: "folder", content } };
  });
  await input.fill("f big");
  await page.clock.runFor(180);
  await resolve([{ ...file("big"), is_dir: true }]);
  await page.clock.runFor(80);
  const lines = page.locator("#preview-content li");
  assert.deepEqual(await lines.allTextContents(), ["图", "a.txt", "… 另有 3 项未显示"]);
  assert.equal(await lines.locator("svg").count(), 2);
});

test("a playing preview stops when the launcher hides; an unplayable one says so", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await page.evaluate(() => {
    // One second of silence.
    const bytes = new Uint8Array(44 + 8000).fill(128);
    const view = new DataView(bytes.buffer);
    const text = (at, s) => [...s].forEach((c, i) => view.setUint8(at + i, c.charCodeAt(0)));
    text(0, "RIFF"); text(8, "WAVEfmt "); text(36, "data");
    view.setUint32(4, 36 + 8000, true);
    view.setUint32(16, 16, true);
    view.setUint16(20, 1, true);
    view.setUint16(22, 1, true);
    view.setUint32(24, 8000, true);
    view.setUint32(28, 8000, true);
    view.setUint16(32, 1, true);
    view.setUint16(34, 8, true);
    view.setUint32(40, 8000, true);
    const url = (data, type) => URL.createObjectURL(new Blob([data], { type }));
    iconFiles["C:\\a.wav"] = url(bytes, "audio/wav");
    iconFiles["C:\\b.wma"] = url(new Uint8Array(64), "audio/x-ms-wma");
  });
  await input.fill("f a");
  await page.clock.runFor(180);
  await resolve([file("a.wav"), file("b.wma")]);
  await page.clock.runFor(100);
  const player = page.locator("#preview-content audio");
  await player.evaluate(async (audio) => { audio.loop = true; await audio.play(); });
  assert.equal(await player.evaluate((audio) => audio.paused), false);
  await page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
  });
  assert.equal(await player.evaluate((audio) => audio.paused), true);
  await input.press("ArrowDown");
  await page.clock.runFor(100);
  await page.locator("#preview-content", { hasText: "无法在这里播放" }).waitFor();
});

test("a preview begins at the top, wherever the last one was scrolled to", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await page.evaluate(() => {
    const preview = (name) => ({
      file_type: "folder", size: 0, modified: 1,
      content: Array.from({ length: 30 }, (_, i) => `📄 ${name}${i}.txt`).join("\n"),
    });
    window.previews = { "C:\\a": preview("a"), "C:\\b": preview("b") };
  });
  await input.fill("f x");
  await page.clock.runFor(180);
  await resolve(["a", "b"].map((name) => ({ ...file(name), is_dir: true, size: 0, modified: 1 })));
  const first = page.locator("#preview-content li").first();
  const shows = async (name) => {
    await page.clock.runFor(80);
    await first.filter({ hasText: `${name}0.txt` }).waitFor();
  };
  const scroll = (to) => page.evaluate((to) => {
    const content = document.getElementById("preview-content");
    if (to) content.scrollTop = to;
    return content.scrollTop;
  }, to);
  await shows("a");
  assert.ok(await scroll(100) > 0);
  await input.press("ArrowDown");
  await shows("b");
  assert.equal(await scroll(), 0);
  // One that was read before is there again at once.
  assert.ok(await scroll(100) > 0);
  await input.press("ArrowUp");
  await shows("a");
  assert.equal(await scroll(), 0);
});

test("the preview says why there is none", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await page.evaluate(() => { window.failures = { get_file_preview: "文件不在了，可能已移走或删除" }; });
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([file("notes.txt")]);
  await page.clock.runFor(80);
  await page.locator("#preview-content").filter({ hasText: "文件不在了" }).waitFor();
});

test("a file that was only in the cloud is previewed once it is downloaded", async (t) => {
  const { page, input, resolve } = await launcher(t);
  const content = page.locator("#preview-content");
  // Downloading changes neither its size nor its date.
  const previewed = (file_type, content) => page.evaluate((preview) => {
    window.previews = { "C:\\plan.txt": { ...preview, size: 5, modified: 9 } };
  }, { file_type, content });
  await previewed("binary", "文件只在云端，打开后才会下载");
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([{ ...file("plan.txt"), size: 5, modified: 9 }, file("other.txt")]);
  await page.clock.runFor(80);
  await content.filter({ hasText: "只在云端" }).waitFor();
  await previewed("text", "周一开会");
  await input.press("ArrowDown");
  await page.clock.runFor(80);
  await content.filter({ hasText: "Text of" }).waitFor();
  await input.press("ArrowUp");
  await page.clock.runFor(80);
  await content.filter({ hasText: "周一开会" }).waitFor();
});

test("late app results do not replace a newer query or schedule another crawl", async (t) => {
  const { input, page, titles, calls, resolve } = await launcher(t);
  await input.fill("slow");
  await input.press("Enter");
  await input.fill("wx");
  await resolve([{ name: "stale", path: "stale.lnk" }]);
  await page.clock.runFor(200);
  assert.deepEqual(await titles(), ["微信", "微信助手"]);
  assert.deepEqual(await calls("launch_app"), []);
  assert.deepEqual(await calls("search_files"), [{ cmd: "search_files", query: "wx", isInline: true }]);
});

test("refresh and stationary hover preserve a manual selection", async (t) => {
  const { input, page, calls } = await launcher(t);
  await input.fill("wx");
  await input.press("ArrowDown");
  await page.locator(".result-item").first().dispatchEvent("pointerover");
  await page.evaluate(() => listeners["apps-updated"]({ payload: [] }));
  assert.equal((await calls("search_apps")).length, 1);
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-1");
  await page.locator(".result-item").first().dispatchEvent("pointermove", { movementX: 3 });
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-0");
});

test("empty file prefixes and clearing the input leave no actionable results", async (t) => {
  const { input, page, calls, titles } = await launcher(t);
  await input.fill("wx");
  await input.fill("find   ");
  await input.press("Enter");
  await page.clock.runFor(500);
  assert.deepEqual(await calls("search_files"), []);
  assert.deepEqual(await calls("launch_app"), []);
  assert.deepEqual(await titles(), []);
  await input.fill("");
  assert.equal(await input.getAttribute("aria-expanded"), "false");
  assert.equal(await input.getAttribute("aria-activedescendant"), null);
});

test("typing reaches the search box after a click and after the settings", async (t) => {
  const { page, input, resolve } = await launcher(t);
  const typed = async (keys) => {
    await page.keyboard.type(keys);
    return input.inputValue();
  };
  await input.fill("wx");
  await page.locator(".result-item").first().click();
  assert.equal(await typed("y"), "wxy");
  await page.locator(".footer").click();
  assert.equal(await typed("z"), "wxyz");

  await page.locator("#settings-toggle").click();
  await page.locator("#settings-cancel").click();
  assert.equal(await typed("!"), "wxyz!");
  await page.locator("#settings-toggle").focus();
  assert.equal(await typed("?"), "wxyz!?");

  // Text in the preview can still be selected.
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([file("notes.txt")]);
  await page.clock.runFor(80);
  await page.getByText("Text of C:\\notes.txt").dblclick();
  assert.notEqual(await page.evaluate(() => getSelection().toString()), "");
  assert.equal(await typed("a"), "C:\\a");

  // So do Backspace and paste.
  const leave = () => input.evaluate((box) => box.blur());
  await leave();
  await page.keyboard.press("Backspace");
  assert.equal(await input.inputValue(), "C:\\");
  await leave();
  await page.keyboard.press("Control+V");
  assert.equal(await page.evaluate(() => document.activeElement.id), "search-input");
});

test("holding Enter does not confirm a system action", async (t) => {
  const { input, page, calls } = await launcher(t);
  await input.fill("> restart");
  await page.keyboard.down("Enter");
  await page.keyboard.down("Enter");
  await page.keyboard.up("Enter");
  assert.deepEqual(await calls("execute_sys_command"), []);
  await input.press("Escape");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await input.press("Enter");
  assert.deepEqual(await calls("execute_sys_command"), []);
});

test("a found installer runs only after a second Enter, asked again after hiding", async (t) => {
  const { input, page, calls, titles, resolve } = await launcher(t);
  await page.evaluate(() => {
    window.answers = [false, false, true];
  });
  await input.fill("f setup");
  await page.clock.runFor(180);
  await resolve([file("setup.exe")]);
  await input.press("Enter");
  assert.deepEqual(await titles(), ["运行“setup.exe”？"]);
  assert.equal(await page.locator(".result-item.danger .result-action").textContent(), "↵ 确认");
  assert.deepEqual(await calls("hide"), []);

  await input.press("Escape");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.clock.runFor(180);
  await resolve([file("setup.exe")]);
  assert.deepEqual(await titles(), ["setup.exe"]);
  await input.press("Enter");
  await input.press("Enter");
  assert.deepEqual((await calls("open_file")).map((c) => c.confirmed), [false, false, true]);
  assert.equal((await calls("hide")).length, 2);
});

test("summoned again while Windows still asks about a program, Enter works", async (t) => {
  const { input, page, calls, resolve } = await launcher(t);
  await page.evaluate(() => { window.answers = [new Promise(() => {})]; });
  await input.fill("f setup");
  await page.clock.runFor(180);
  await resolve([file("setup.exe")]);
  await input.press("Enter");
  // A second Enter does not open it twice.
  await input.press("Enter");
  assert.equal((await calls("open_file")).length, 1);
  await page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await input.fill("wx");
  await input.press("Enter");
  assert.deepEqual((await calls("launch_app")).map((c) => c.path), ["微信.lnk"]);
});

test("hiding stops the reading of deeper folders; the next summon goes on", async (t) => {
  const { input, page, calls, resolve, titles } = await launcher(t);
  await input.fill("f report");
  await page.clock.runFor(180);
  await resolve({ files: [file("report.txt")], complete: false });
  await page.waitForFunction(() => pending.length === 1);
  await input.press("Escape");
  assert.equal((await calls("cancel_file_search")).length, 1);
  // The list stays, and what a cancelled search still answers is not shown.
  assert.deepEqual(await titles(), ["report.txt"]);
  await resolve({ files: [], complete: true });
  assert.deepEqual(await titles(), ["report.txt"]);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.waitForFunction(() => pending.length === 1);
  assert.equal((await calls("search_files")).length, 3);
  await resolve([file("report.txt"), file("report 2.txt")]);
  assert.deepEqual(await titles(), ["report.txt", "report 2.txt"]);
});

test("on a slow disk a file search says that it goes on, and the first files come early", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  const asked = async () => {
    await page.waitForFunction(() => pending.length === 1);
    const { after, wait } = (await calls("search_files")).at(-1);
    return { after, wait };
  };
  await input.fill("f report");
  await page.clock.runFor(180);
  await resolve({ files: [], complete: false, stage: "nothing" });
  assert.deepEqual(await asked(), { after: "nothing", wait: undefined });
  await page.locator(".results-empty", { hasText: "正在搜索…" }).waitFor();
  await resolve({ files: [file("my report.txt")], complete: false, stage: "early" });
  await page.locator(".result-item").waitFor();
  assert.deepEqual(await asked(), { after: "early", wait: undefined });
  await resolve({ files: [file("report.txt"), file("my report.txt")], complete: false, stage: "near" });
  assert.deepEqual(await asked(), { after: undefined, wait: true });
  assert.deepEqual(await titles(), ["report.txt", "my report.txt"]);
  await resolve({ files: [file("report.txt")], complete: true, stage: "done" });
  await page.locator(".result-item").nth(1).waitFor({ state: "detached" });

  await input.fill("f absent");
  await page.clock.runFor(180);
  await resolve({ files: [], complete: false, stage: "nothing" });
  assert.deepEqual(await asked(), { after: "nothing", wait: undefined });
  await resolve({ files: [], complete: true, stage: "done" });
  await page.locator(".results-empty", { hasText: "无搜索匹配项" }).waitFor();
});

test("a file search left while it goes on does not say so for ever", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await input.fill("f absent");
  await page.clock.runFor(180);
  await resolve({ files: [], complete: false, stage: "nothing" });
  await page.locator(".results-empty", { hasText: "正在搜索…" }).waitFor();
  await page.waitForFunction(() => pending.length === 1);
  await page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await page.waitForFunction(() => pending.length === 2);
  await resolve({ files: [], complete: true, stage: "done" });
  await resolve({ files: [], complete: true, stage: "done" });
  await page.locator(".results-empty", { hasText: "无搜索匹配项" }).waitFor();
});

test("a second query can finish before a cancelled disk request", async (t) => {
  const { input, page, titles, resolve } = await launcher(t);
  await input.fill("f old");
  await page.clock.runFor(180);
  await input.fill("f new");
  await page.clock.runFor(180);
  await resolve([file("new.txt")], 1);
  await resolve([file("old.txt")]);
  assert.deepEqual(await titles(), ["new.txt"]);
  assert.equal(await page.locator("#results-list").getAttribute("aria-busy"), null);
});

test("Enter respects an earlier arrow key waiting for a file row", async (t) => {
  const { input, calls, resolve } = await launcher(t);
  await input.fill("wx");
  await input.press("ArrowDown");
  await input.press("ArrowDown");
  await input.press("Enter");
  assert.deepEqual(await calls("launch_app"), []);
  await resolve([file("wx.txt")]);
  assert.equal((await calls("open_file"))[0].path, "C:\\wx.txt");
});

test("a delayed startup cache cannot overwrite the refreshed app list", async (t) => {
  const { page, calls } = await launcher(t, { delayScan: true });
  await page.evaluate(() => {
    const menu = { name: "Editor", path: "Editor.lnk", target: "Editor.exe" };
    const portable = { name: "绘图", path: "Draw.exe", target: "Draw.exe" };
    listeners["apps-updated"]({ payload: [menu, portable] });
    finishScan([menu]);
  });
  assert.deepEqual(await page.locator(".recent-name").allTextContents(), ["Editor", "绘图"]);
  await page.locator(".recent-card").last().dispatchEvent("click");
  assert.equal((await calls("launch_app"))[0].path, "Draw.exe");
});

test("the home page says that apps are still loading, not that there are none", async (t) => {
  const { page } = await launcher(t, { delayScan: true });
  assert.equal(await page.locator(".recent-empty").textContent(), "正在加载应用…");
  await page.evaluate(() => finishScan([]));
  await page.locator(".recent-empty").filter({ hasText: "无可用应用" }).waitFor();
});

test("Enter before the first app list waits for the app instead of searching the web", async (t) => {
  const { page, input, calls, resolve } = await launcher(t, { delayScan: true });
  const enter = async () => {
    await input.fill("slow");
    await input.press("Enter");
    await resolve([]); // No app is known yet,
    await page.waitForFunction(() => pending.length === 1);
    await resolve([]); // and no file has the name.
    await page.locator(".result-title", { hasText: "在必应搜索" }).waitFor();
  };
  // Left and opened again, the launcher no longer acts on it.
  await enter();
  await input.press("Escape");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await input.fill("");
  await page.evaluate(() => { pending.length = 0; });
  await enter();
  assert.deepEqual(await calls("open_search"), []);
  await page.evaluate(() => finishScan([]));
  await page.waitForFunction(() => pending.length === 1);
  await resolve([{ name: "Slow", path: "Slow.lnk", target: "Slow.exe" }]);
  await page.waitForFunction(() => calls.some((c) => c.cmd === "launch_app"));
  assert.deepEqual((await calls("launch_app")).map((c) => c.path), ["Slow.lnk"]);
  assert.deepEqual(await calls("open_search"), []);
});

test("Enter is not lost when a new app list arrives while it waits", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  const enter = async () => {
    await input.fill("slow");
    await input.press("Enter");
    await resolve([]);
    await page.waitForFunction(() => pending.length === 1);
    await page.evaluate(() => listeners["apps-updated"]({ payload: [] }));
    await page.waitForFunction(() => pending.length === 2);
  };
  // Typing on still takes it back.
  await enter();
  await input.fill("wx");
  await resolve([]);
  await resolve([{ name: "Slow", path: "Slow.lnk", target: "Slow.exe" }]);
  await page.clock.runFor(100);
  assert.deepEqual(await calls("launch_app"), []);

  await enter();
  await resolve([]); // The file search of the first try.
  await resolve([{ name: "Slow", path: "Slow.lnk", target: "Slow.exe" }]);
  await page.waitForFunction(() => calls.some((c) => c.cmd === "launch_app"));
  assert.deepEqual((await calls("launch_app")).map((c) => c.path), ["Slow.lnk"]);
});

test("clear the search while files are loading without restoring results", async (t) => {
  const { input, page, calls, resolve, titles } = await launcher(t);
  await input.fill("wx");
  await page.clock.runFor(180);
  await input.fill("");
  await resolve([file("late.txt")]);
  await page.clock.runFor(100);
  assert.equal((await calls("cancel_file_search")).length, 1);
  assert.deepEqual(await titles(), []);
  assert.deepEqual(await calls("get_file_preview"), []);
  assert.equal(await page.locator("#welcome-screen").isVisible(), true);
});

// A file list whose first preview holds a frame with the keyboard, as a PDF
// has after a click.
async function keyboardInPdf({ page, input, resolve }) {
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([file("notes.txt"), file("more.txt")]);
  await page.clock.runFor(80);
  await page.getByText("Text of C:\\notes.txt").waitFor();
  await page.evaluate(() => new Promise((done) => {
    const frame = document.createElement("iframe");
    frame.srcdoc = "PDF";
    frame.onload = done;
    document.getElementById("preview-content").replaceChildren(frame);
  }));
  await page.locator("#preview-content iframe").click();
  assert.equal(await page.evaluate(() => document.activeElement.tagName), "IFRAME");
}

test("a click on a result takes the keyboard back from a PDF", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await keyboardInPdf({ page, input, resolve });
  await page.locator(".result-item").nth(1).click();
  await page.keyboard.press("Enter");
  assert.deepEqual((await calls("open_file")).map((c) => c.path), ["C:\\more.txt"]);
});

test("a launcher left from inside a PDF is ready to type in at the next summon", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await page.clock.runFor(1000);
  await keyboardInPdf({ page, input, resolve });
  await page.evaluate(() => {
    document.hasFocus = () => false;
    listeners["tauri://blur"]({});
  });
  await page.clock.runFor(500);
  assert.equal((await calls("hide_if_left")).length, 1);
  assert.equal(await page.evaluate(() => document.activeElement.id), "search-input");
});

test("Space in a player is for the player, letters still search", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await input.fill("f a");
  await page.clock.runFor(180);
  await resolve([file("a.txt")]);
  await page.clock.runFor(80);
  await page.getByText("Text of C:\\a.txt").waitFor();
  await page.evaluate(() => {
    const player = document.createElement("audio");
    player.controls = true;
    document.getElementById("preview-content").replaceChildren(player);
    player.focus();
  });
  assert.equal(await page.evaluate(() => document.activeElement.tagName), "AUDIO");
  await page.keyboard.press("Space");
  assert.equal(await page.evaluate(() => document.activeElement.tagName), "AUDIO");
  assert.equal(await input.inputValue(), "f a");
  await page.keyboard.type("b");
  assert.equal(await input.inputValue(), "f ab");
});

test("files from deeper folders join the list until the user chooses", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  const search = async (query, files) => {
    await input.fill(query);
    await page.clock.runFor(180);
    await resolve({ files, complete: false });
  };
  await search("report", [file("old report.txt")]);
  await page.waitForFunction(() => pending.length === 1);
  assert.deepEqual((await calls("search_files")).at(-1), {
    cmd: "search_files", query: "report", isInline: true, wait: true,
  });
  await resolve({ files: [file("report.txt"), file("old report.txt")], complete: true });
  await page.locator(".result-title", { hasText: /^report.txt$/ }).waitFor();
  assert.deepEqual(await titles(), ["report.txt", "old report.txt", ...webSearch("report")]);
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-0");

  // No key or click chose the web. The first local result takes its place.
  await search("budget", []);
  await page.waitForFunction(() => pending.length === 1);
  await resolve({ files: [file("budget.txt")], complete: true });
  await page.locator(".result-title", { hasText: "budget.txt" }).waitFor();
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-0");
  await input.press("Enter");
  assert.equal((await calls("open_file")).at(-1).path, "C:\\budget.txt");
  assert.deepEqual(await calls("open_search"), []);

  await search("notes", [file("a notes.txt"), file("b notes.txt")]);
  await input.press("ArrowDown");
  await page.waitForFunction(() => pending.length === 1);
  await resolve({ files: [file("notes.txt")], complete: true });
  await page.clock.runFor(100);
  assert.deepEqual((await titles()).slice(0, 2), ["a notes.txt", "b notes.txt"]);
});

test("a queued Enter waits for the first local hit, never a provisional web row", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await input.fill("季度预算");
  await input.press("Enter");
  await resolve({ files: [], complete: false, stage: "nothing" });
  await page.waitForFunction(() => pending.length === 1);
  assert.deepEqual(await calls("open_search"), []);
  await resolve({ files: [file("季度预算.xlsx")], complete: false, stage: "early" });
  assert.equal((await calls("open_file")).at(-1).path, "C:\\季度预算.xlsx");
  assert.deepEqual(await calls("open_search"), []);
});

test("an explicit web choice can still win while the disk is busy", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await input.fill("budget");
  await page.clock.runFor(180);
  await resolve({ files: [], complete: false, stage: "nothing" });
  await page.waitForFunction(() => pending.length === 1);
  await input.press("ArrowDown");
  await resolve([file("budget.txt")]);
  await input.press("Enter");
  assert.equal((await calls("open_search")).at(-1).url, "https://chatgpt.com/?hints=search&q=budget");
  assert.deepEqual(await calls("open_file"), []);
});

test("a search cut short says so, and Enter still opens the web search", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await input.fill("budget");
  await page.clock.runFor(180);
  await resolve({ files: [], complete: false, stage: "nothing" });
  await page.waitForFunction(() => pending.length === 1);
  await resolve({ files: [], complete: true, stage: "limited" });
  await page.locator("#search-status", { hasText: "部分目录未搜完" }).waitFor();
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-0");
  assert.deepEqual(await calls("open_search"), []);
  await input.press("Enter");
  assert.equal((await calls("open_search")).at(-1).url, "https://www.bing.com/search?q=budget");
});

test("a failed follow-up search cannot turn a pending Enter into a browser request", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await input.fill("budget");
  await input.press("Enter");
  await page.evaluate(() => { window.failures = { search_files: "offline" }; });
  await resolve({ files: [], complete: false, stage: "nothing" });
  await page.locator("#search-status", { hasText: "文件搜索失败" }).waitFor();
  assert.equal(await input.getAttribute("aria-activedescendant"), null);
  assert.deepEqual(await calls("open_search"), []);
});

test("file limits are visible without adding a selectable row", async (t) => {
  const { page, input, titles, resolve } = await launcher(t);
  const files = Array.from({ length: 30 }, (_, i) => file("report" + i + ".txt"));
  for (const [query, count] of [["report", 15], ["f report", 20]]) {
    await input.fill(query);
    await page.clock.runFor(180);
    await resolve(files);
    assert.equal((await titles()).length, count);
    assert.match(await page.locator(".footer").innerText(), new RegExp("前 " + count + " 项"));
  }
  await input.fill("f absent");
  await page.clock.runFor(180);
  await resolve({ files: [], complete: true, stage: "limited" });
  assert.match(await page.locator(".results-empty").innerText(), /未搜完/);
  await input.fill("");
  assert.match(await page.locator(".footer").innerText(), /共 \d+ 个应用/);
});

test("no row moves under the mouse once it is on the first one", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  const first = page.locator(".result-item").first();
  await input.fill("report");
  await page.clock.runFor(180);
  await resolve({ files: [file("report.txt")], complete: false });
  await page.waitForFunction(() => pending.length === 1);
  // It is selected already, so this changes nothing to see.
  await first.dispatchEvent("pointermove", { movementX: 3 });
  await resolve([file("a report.txt"), file("report.txt")]);
  await page.clock.runFor(100);
  assert.equal((await titles())[0], "report.txt");

  // The same for a list that is brought up to date after a summon.
  await page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await page.waitForFunction(() => pending.length === 1);
  await first.click();
  await resolve([file("a report.txt"), file("report.txt")]);
  await page.clock.runFor(100);
  await first.dispatchEvent("dblclick");
  assert.deepEqual((await calls("open_file")).map((c) => c.path), ["C:\\report.txt"]);
});

test("a mouse on the web search does not keep the files away", async (t) => {
  const { page, input, titles, resolve } = await launcher(t);
  await input.fill("report");
  await page.clock.runFor(180);
  await resolve({ files: [], complete: false });
  await page.waitForFunction(() => pending.length === 1);
  await page.locator(".result-item").first().dispatchEvent("pointermove", { movementX: 3 });
  await resolve([file("report.txt")]);
  await page.locator(".result-title", { hasText: "report.txt" }).waitFor();
  assert.equal((await titles())[0], "report.txt");
});

test("the list does not scroll under the mouse", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await input.fill("C:\\Big\\");
  await page.clock.runFor(180);
  await resolve(Array.from({ length: 30 }, (_, i) => file(`${i}.txt`)));
  // A turn of the wheel leaves a row half in view at the lower edge.
  const [top, half] = await page.evaluate(() => {
    const view = document.getElementById("results-left-col");
    view.scrollTop = 100;
    const end = view.getBoundingClientRect().bottom;
    const rows = [...document.querySelectorAll(".result-item")];
    return [view.scrollTop, rows.findIndex((row) => row.getBoundingClientRect().bottom > end + 1)];
  });
  const scrolled = () => page.evaluate(() => document.getElementById("results-left-col").scrollTop);
  await page.locator(".result-item").nth(half).dispatchEvent("pointermove", { movementY: 3 });
  assert.equal(await page.locator(".result-item.selected .result-title").textContent(), `${half}.txt`);
  assert.equal(await scrolled(), top);
  // The arrow keys still bring their row into view.
  await input.press("ArrowDown");
  assert.notEqual(await scrolled(), top);
});

test("web fallback runs only after a completed inline search with no hits", async (t) => {
  const { input, calls, resolve } = await launcher(t);
  await input.fill("未找到 & more");
  await input.press("Enter");
  assert.deepEqual(await calls("open_search"), []);
  await resolve([]);
  assert.deepEqual(await calls("open_search"), [{
    cmd: "open_search",
    url: "https://www.bing.com/search?q=" + encodeURIComponent("未找到 & more"),
  }]);
});

test("Shift+Enter shows where an app's program is; a store app just opens", async (t) => {
  const { page, input, calls } = await launcher(t);
  const hints = page.locator("#footer-hints");
  await page.evaluate(() => { window.targets = { 微信: "D:\\WeChat\\WeChat.exe" }; });
  await input.fill("wx");
  assert.match(await hints.textContent(), /所在文件夹/);
  await input.press("Shift+Enter");
  assert.equal((await calls("show_in_folder"))[0].path, "D:\\WeChat\\WeChat.exe");
  assert.deepEqual(await calls("launch_app"), []);
  await input.press("ArrowDown");
  assert.doesNotMatch(await hints.textContent(), /所在文件夹/);
  await input.press("Shift+Enter");
  assert.equal((await calls("launch_app"))[0].path, "微信助手.lnk");
});

test("typing patches the rows in place instead of rebuilding the list", async (t) => {
  const { page, input, titles, resolve } = await launcher(t);
  await input.fill("w");
  assert.deepEqual(await titles(), ["微信", "微信助手", "WPS", ...webSearch("w")]);
  await page.evaluate(() => {
    window.rows = [...document.querySelectorAll(".result-item")];
    window.icon = document.querySelector(".result-icon");
    window.added = 0;
    new MutationObserver((records) => {
      for (const record of records) {
        for (const node of record.addedNodes) if (node.classList?.contains("result-item")) added++;
      }
    }).observe(document.getElementById("results-list"), { childList: true });
  });
  await input.fill("wx");
  assert.deepEqual(await titles(), ["微信", "微信助手"]);
  assert.deepEqual(await page.evaluate(() => [
    rows[0] === document.querySelector(".result-item"),
    rows[1].isConnected,
    rows[2].isConnected,
    icon === document.querySelector(".result-icon"),
    added,
  ]), [true, true, false, true, 0]);
  await page.clock.runFor(180);
  await resolve([file("wx.txt")]);
  assert.deepEqual(await titles(), ["微信", "微信助手", "wx.txt", ...webSearch("wx")]);
  // Only the file row and the two web searches are new, and they do not slide in
  // under rows that are already on screen.
  assert.equal(await page.evaluate(() => added), 3);
  assert.deepEqual(await page.locator(".result-item").evaluateAll((rows) =>
    rows.map((row) => getComputedStyle(row).animationName)), ["itemSlide", "itemSlide", "none", "none", "none"]);
});

test("refining a path keeps the rows until the new listing patches them", async (t) => {
  const { page, input, titles, resolve } = await launcher(t);
  const dir = (name) => ({ name, path: "C:\\" + name, is_dir: true });
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([dir("Users"), dir("Windows")]);
  await page.evaluate(() => { window.rows = [...document.querySelectorAll(".result-item")]; });
  await input.fill("C:\\W");
  assert.deepEqual(await titles(), ["Users", "Windows"]);
  // The old rows are inert until then.
  await page.locator(".result-item").first().dispatchEvent("dblclick");
  assert.equal(await input.inputValue(), "C:\\W");
  await page.clock.runFor(180);
  await resolve([dir("Windows")]);
  assert.deepEqual(await titles(), ["Windows"]);
  assert.equal(await page.evaluate(() => rows[0] === document.querySelector(".result-item")), true);
});

test("files that came or went while the launcher was hidden", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  const hideAndSummon = () => page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await input.fill("notes");
  await page.clock.runFor(180);
  await resolve([file("a notes.txt"), file("b notes.txt")]);
  await input.press("ArrowDown");
  await hideAndSummon();
  // The old list can be used meanwhile, and the selected file stays selected.
  assert.deepEqual((await titles()).slice(0, 2), ["a notes.txt", "b notes.txt"]);
  await resolve([file("a new notes.txt"), file("a notes.txt"), file("b notes.txt")]);
  await page.locator(".result-title", { hasText: "a new notes.txt" }).waitFor();
  assert.equal(await page.locator(".result-item.selected .result-title").textContent(), "b notes.txt");

  // Without the selected file, the first is selected as in a new search.
  await hideAndSummon();
  await resolve([file("a new notes.txt"), file("a notes.txt")]);
  await page.locator(".result-title", { hasText: "b notes.txt" }).waitFor({ state: "detached" });
  assert.equal(await page.locator(".result-item.selected .result-title").textContent(), "a new notes.txt");

  // Left again before the answer, nothing is lost, and a late answer from a
  // stopped search is not shown.
  await hideAndSummon();
  await page.waitForFunction(() => pending.length === 1);
  await hideAndSummon();
  await page.waitForFunction(() => pending.length === 2);
  await resolve([]);
  assert.deepEqual((await titles()).slice(0, 2), ["a new notes.txt", "a notes.txt"]);
  await resolve([file("a new notes.txt"), file("a notes.txt")]);

  // Apps alone need no look at the disk.
  await input.fill("w");
  const asked = (await calls("search_files")).length;
  await hideAndSummon();
  assert.equal((await calls("search_files")).length, asked);
});

test("a folder with too many files says how many are missing", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  await input.fill("C:\\Big\\");
  await page.clock.runFor(180);
  const files = Array.from({ length: 200 }, (_, i) => file(`${i}.txt`));
  await resolve({ files, more: 4312 });
  const shown = await titles();
  assert.equal(shown.length, 201);
  assert.deepEqual(shown.slice(-2), ["199.txt", "还有 4312 项没有列出"]);
  await page.locator(".result-item").last().dispatchEvent("dblclick");
  assert.deepEqual(await calls("open_folder"), [{ cmd: "open_folder", path: "C:\\Big\\" }]);
});

test("hiding keeps a finished list; summoning again repaints nothing if no file changed", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await input.fill("wx");
  await page.clock.runFor(180);
  await resolve([file("wx.txt")]);
  await page.evaluate(() => {
    window.mutations = 0;
    new MutationObserver((records) => { mutations += records.length; }).observe(
      document.getElementById("results-list"),
      { childList: true, subtree: true, attributes: true, characterData: true },
    );
  });
  await input.press("Escape");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await page.waitForFunction(() => pending.length === 2);
  await resolve([]);
  await resolve([file("wx.txt")]);
  assert.equal(await page.evaluate(() => mutations), 0);
  assert.equal((await calls("search_apps")).length, 1);
  assert.equal((await calls("search_files")).length, 3);
  await input.press("ArrowDown");
  await input.press("Enter");
  assert.equal((await calls("launch_app"))[0].path, "微信助手.lnk");
});

test("hiding before the files arrive stops the scan and focus reruns the query", async (t) => {
  const { page, input, calls, titles, resolve } = await launcher(t);
  await input.fill("wx");
  await input.press("Escape");
  await page.clock.runFor(500);
  assert.deepEqual(await calls("search_files"), []);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  assert.equal((await calls("search_apps")).length, 2);
  await page.clock.runFor(180);
  await resolve([file("wx.txt")]);
  assert.deepEqual(await titles(), ["微信", "微信助手", "wx.txt", ...webSearch("wx")]);
});

test("a screen reader hears each row once and no closed preview", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([file("notes.txt")]);
  await page.clock.runFor(80);
  await page.locator("#preview-meta").filter({ hasText: "文本" }).waitFor();
  await input.fill("wx");
  const row = page.getByRole("option", { name: "微信 微信 应用", exact: true });
  assert.equal(await row.count(), 1);
  assert.equal(await page.locator("#preview-header").isVisible(), false);
});

test("a click elsewhere right after summoning hides the launcher too", async (t) => {
  const { page, calls } = await launcher(t);
  await page.clock.runFor(1000);
  // Once after the page has heard of the focus, once before.
  for (const heard of [true, false]) {
    const before = (await calls("hide_if_left")).length;
    await page.evaluate((heard) => {
      if (heard) window.dispatchEvent(new Event("focus"));
      document.hasFocus = () => false;
      window.dispatchEvent(new Event("blur"));
      listeners["tauri://blur"]({});
    }, heard);
    await page.clock.runFor(500);
    assert.equal((await calls("hide_if_left")).length, before + 1);
  }
  // Summoned again at once, it stays.
  await page.evaluate(() => {
    window.dispatchEvent(new Event("focus"));
    window.dispatchEvent(new Event("blur"));
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await page.clock.runFor(500);
  assert.equal((await calls("hide_if_left")).length, 2);
});

test("an app list refresh while hidden waits for the next summon", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await input.fill("wx");
  await page.clock.runFor(180);
  await resolve([]);
  await page.evaluate(() => {
    document.hasFocus = () => false;
    listeners["apps-updated"]({ payload: [] });
  });
  await page.clock.runFor(500);
  assert.equal((await calls("search_apps")).length, 1);
  assert.equal((await calls("search_files")).length, 1);
  await page.evaluate(() => {
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  assert.equal((await calls("search_apps")).length, 2);
});

test("summon reuses the empty focused box and restores it if focus moved", async (t) => {
  const { page, input } = await launcher(t);
  await input.focus();
  const ready = await input.evaluate((box) => {
    const calls = [];
    for (const name of ["focus", "select"]) {
      const original = box[name].bind(box);
      box[name] = (...args) => {
        calls.push(name);
        return original(...args);
      };
    }
    window.dispatchEvent(new Event("focus"));
    return calls;
  });
  assert.deepEqual(ready, []);
  await input.evaluate((box) => box.blur());
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.keyboard.type("w");
  assert.equal(await input.inputValue(), "w");
});

test("typing right after summoning keeps every letter", async (t) => {
  const { page, input } = await launcher(t);
  await input.fill("old");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.keyboard.type("w");
  await page.clock.runFor(500);
  await page.keyboard.type("x");
  assert.equal(await input.inputValue(), "wx");
  // Settings that were left open keep the keyboard.
  await page.locator("#settings-toggle").click();
  await page.clock.runFor(500);
  await page.locator("#custom-dirs-input").focus();
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.clock.runFor(500);
  assert.equal(await page.evaluate(() => document.activeElement.id), "custom-dirs-input");
});

test("letters typed while the launcher starts are searched, and none is replaced", async (t) => {
  const { page, input, titles } = await launcher(t);
  await page.addInitScript(() => {
    const { core } = window.__TAURI__;
    const { invoke } = core;
    const wait = new Promise((resolve) => { window.letGo = resolve; });
    core.invoke = async (cmd, args) => {
      if (cmd === "get_settings") await wait;
      return invoke(cmd, args);
    };
  });
  await page.reload();
  await page.keyboard.type("w");
  assert.equal(await input.inputValue(), "w");
  await page.evaluate(() => letGo());
  await page.locator("#footer-status").filter({ hasText: /共 \d+ 个应用/ }).waitFor({ state: "attached" });
  assert.deepEqual((await titles()).slice(0, 2), ["微信", "微信助手"]);
  await page.keyboard.type("x");
  assert.equal(await input.inputValue(), "wx");
});

test("a click into the PDF is no blur; leaving the launcher from there hides it", async (t) => {
  const { page, calls } = await launcher(t);
  await page.clock.runFor(1000);
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await page.clock.runFor(500);
  assert.deepEqual(await calls("stop_bg_capture"), []);
  assert.deepEqual(await calls("hide_if_left"), []);
  await page.evaluate(() => {
    document.hasFocus = () => false;
    listeners["tauri://blur"]({});
  });
  await page.clock.runFor(500);
  assert.equal((await calls("stop_bg_capture")).length, 1);
  assert.equal((await calls("hide_if_left")).length, 1);
});

test("a press on an app's icon that moves a little still opens the app", async (t) => {
  const { page, calls } = await launcher(t);
  await page.evaluate(() => {
    iconFiles["a.png"] = document.createElement("canvas").toDataURL();
    listeners["apps-updated"]({
      payload: [{ name: "App", path: "a.lnk", target: "a.exe", icon_path: "a.png" }],
    });
  });
  await page.waitForFunction(() => document.querySelector("img.recent-icon")?.naturalWidth > 0);
  const box = await page.locator("img.recent-icon").boundingBox();
  await page.mouse.move(box.x + 12, box.y + 20);
  await page.mouse.down();
  await page.mouse.move(box.x + 24, box.y + 24, { steps: 6 });
  await page.mouse.up();
  assert.equal((await calls("launch_app"))[0]?.path, "a.lnk");
});

test("a name that is cut off shows whole in a tooltip", async (t) => {
  const { page, input, resolve } = await launcher(t);
  const long = "很长的名字".repeat(12);
  const tooltip = async (selector) => {
    await page.locator(selector).hover();
    return page.locator(selector).getAttribute("title");
  };
  await page.evaluate((long) => listeners["apps-updated"]({
    payload: ["App", long].map((name) => ({ name, path: name + ".lnk", target: "a.exe" })),
  }), long);
  assert.equal(await tooltip("#recent-card-0 .recent-name"), null);
  assert.equal(await tooltip("#recent-card-1 .recent-name"), long);
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([file(long + ".txt"), file("b.txt")]);
  assert.equal(await tooltip("#result-option-1 .result-title"), null);
  assert.equal(await tooltip("#result-option-0 .result-title"), long + ".txt");
  assert.equal(await tooltip("#result-option-0 .result-subtitle"), "C:\\" + long + ".txt");
  await page.clock.runFor(80);
  assert.equal(await tooltip("#preview-header"), long + ".txt");
});

test("a late icon replaces the placeholder in a kept row and on the home page", async (t) => {
  const { page, input } = await launcher(t);
  const placeholder = (selector) => page.locator(selector).and(page.locator('[data-kind="app"]'));
  const loaded = (selector) => page.waitForFunction((selector) => {
    const icon = document.querySelector(selector);
    return icon.tagName === "IMG" && icon.naturalWidth > 0;
  }, selector);
  await page.evaluate(() => {
    iconPaths["微信"] = "wx.png";
    listeners["apps-updated"]({
      payload: [{ name: "微信", path: "微信.lnk", target: "微信", icon_path: "wx.png" }],
    });
  });
  await placeholder(".recent-icon").waitFor();
  await input.fill("wx");
  await placeholder('.result-icon[data-app-path="微信.lnk"]').waitFor();
  await page.evaluate(() => { window.row = document.querySelector(".result-item"); });
  await input.fill("w");
  assert.equal(await placeholder('.result-icon[data-app-path="微信.lnk"]').count(), 1);

  await page.evaluate(() => {
    const canvas = document.createElement("canvas");
    iconFiles["wx.png"] = canvas.toDataURL();
    listeners["icon-ready"]({ payload: "微信.lnk" });
  });
  await loaded(".result-icon");
  assert.equal(await page.evaluate(() => row === document.querySelector(".result-item")), true);
  await input.fill("");
  await loaded(".recent-icon");
});

const appList = (page, count) => page.evaluate((count) => {
  listeners["apps-updated"]({
    payload: Array.from({ length: count }, (_, i) => ({ name: "App" + i, path: i + ".lnk", target: i + ".exe" })),
  });
}, count);

test("arrow keys pick a home page app while the search box keeps focus", async (t) => {
  const { page, input, calls } = await launcher(t);
  await appList(page, 8);
  const selected = () => page.locator(".recent-card.selected .recent-name").allTextContents();
  await input.press("Enter");
  assert.deepEqual(await calls("launch_app"), []);
  await input.press("ArrowDown");
  assert.deepEqual(await selected(), ["App0"]);
  await input.press("ArrowUp");
  assert.deepEqual(await selected(), []);
  await input.press("ArrowRight");
  await input.press("ArrowRight");
  await input.press("ArrowDown");
  assert.deepEqual(await selected(), ["App5"]);
  assert.equal(await input.getAttribute("aria-activedescendant"), "recent-card-5");
  await input.press("Enter");
  assert.equal((await calls("launch_app"))[0].path, "5.lnk");
  await input.press("ArrowDown");
  await input.fill("wx");
  assert.deepEqual(await selected(), []);
  assert.equal(await input.getAttribute("aria-activedescendant"), "result-option-0");
});

test("the selection shows in a Windows contrast theme", async (t) => {
  const { page, input } = await launcher(t);
  await page.emulateMedia({ forcedColors: "active" });
  await appList(page, 8);
  const marked = (selector) => page.locator(selector).evaluateAll((elements) =>
    elements.flatMap((element, i) => {
      const { outlineStyle, backgroundImage, boxShadow } = getComputedStyle(element);
      return [outlineStyle, backgroundImage, boxShadow].some((v) => v !== "none") ? i : [];
    }));
  await input.press("ArrowDown");
  assert.deepEqual(await marked(".recent-card"), [0]);
  await input.fill("wx");
  await input.press("ArrowDown");
  assert.deepEqual(await marked(".result-item"), [1]);
});

test("Enter presses a button focused with Tab", async (t) => {
  const { page, calls } = await launcher(t);
  await appList(page, 2);
  await page.locator(".recent-card").nth(1).press("Enter");
  assert.equal((await calls("launch_app"))[0].path, "1.lnk");
  await page.locator("#settings-toggle").press("Enter");
  assert.equal(await page.locator("#settings-overlay.active").count(), 1);
});

test("arrow keys after Tab take Enter along to what they highlight", async (t) => {
  const { page, input, calls } = await launcher(t);
  const focused = () => page.evaluate(() => document.activeElement.id);
  await appList(page, 8);
  await page.locator(".recent-card").nth(1).focus();
  await page.keyboard.press("ArrowRight");
  assert.deepEqual(await page.locator(".recent-card.selected .recent-name").allTextContents(), ["App2"]);
  assert.equal(await focused(), "search-input");
  await page.keyboard.press("Enter");
  assert.deepEqual((await calls("launch_app")).map((c) => c.path), ["2.lnk"]);

  await input.fill("wx");
  await page.locator("#settings-toggle").focus();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  assert.deepEqual((await calls("launch_app")).map((c) => c.path), ["2.lnk", "微信助手.lnk"]);
  assert.equal(await page.locator("#settings-overlay.active").count(), 0);
});

test("footer hints follow the selection", async (t) => {
  const { page, input, resolve } = await launcher(t);
  const hints = () => page.locator("#footer-hints").textContent();
  assert.match(await hints(), /系统命令/);
  await input.fill("wx");
  assert.match(await hints(), /Enter打开/);
  await page.clock.runFor(180);
  await resolve([file("wx.txt")]);
  await input.press("ArrowDown");
  await input.press("ArrowDown");
  assert.match(await hints(), /Shift\+Enter所在文件夹/);
  await input.fill("");
  assert.match(await hints(), /系统命令/);
});

test("a file that does not open is reported until the user goes on", async (t) => {
  const { page, input, resolve } = await launcher(t);
  const footer = page.locator("#footer-status");
  const before = await footer.textContent();
  await page.evaluate(() => {
    window.answers = { shift: () => Promise.reject("找不到文件") };
  });
  await input.fill("C:\\");
  await page.clock.runFor(180);
  await resolve([file("a.txt")]);
  await input.press("Enter");
  await footer.filter({ hasText: "没能打开：找不到文件" }).waitFor();
  await input.fill("w");
  assert.equal(await footer.textContent(), before);
});

// Contrast of a text with the background of the element it stands on.
const contrast = (page, selector) => page.locator(selector).evaluate((element) => {
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d");
  context.fillStyle = "#808080"; // Whatever is behind the settings.
  context.fillRect(0, 0, 1, 1);
  const paint = (colour) => {
    context.fillStyle = colour;
    context.fillRect(0, 0, 1, 1);
    const [r, g, b] = [...context.getImageData(0, 0, 1, 1).data].map((v) =>
      v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const below = [];
  for (let e = element; e; e = e.parentElement) below.unshift(getComputedStyle(e).backgroundColor);
  const back = below.map(paint).at(-1);
  const text = paint(getComputedStyle(element).color);
  return (Math.max(back, text) + 0.05) / (Math.min(back, text) + 0.05);
});

test("the coloured texts of the settings can be read in both themes", async (t) => {
  const { page } = await launcher(t);
  await page.addStyleTag({ content: "* { transition: none !important; }" });
  await page.locator("#settings-toggle").click();
  await page.locator("#record-btn").evaluate((button) => button.classList.add("recording"));
  for (const theme of ["dark", "light"]) {
    await pickTheme(page, theme);
    for (const selector of [".tab-btn.active", "#record-btn", "#settings-error", "#settings-save"]) {
      const ratio = await contrast(page, selector);
      assert.ok(ratio >= 4.5, `${theme} ${selector}: ${ratio.toFixed(2)}`);
    }
  }
});

test("switches, sliders and the open tab show in a Windows contrast theme", async (t) => {
  const { page } = await launcher(t);
  await page.addStyleTag({ content: "* { transition: none !important; }" });
  await page.emulateMedia({ forcedColors: "active" });
  await page.locator("#settings-toggle").click();
  const colour = (selector, pseudo) => page.locator(selector).evaluate((element, pseudo) =>
    getComputedStyle(element, pseudo).backgroundColor, pseudo);
  const toggle = "#autostart-toggle + .slider";
  const off = [await colour(toggle), await colour(toggle, "::before")];
  await page.locator(toggle).click();
  const on = [await colour(toggle), await colour(toggle, "::before")];
  assert.notEqual(off[0], off[1]);
  assert.notEqual(on[0], on[1]);
  assert.notEqual(on[0], off[0]);
  assert.notEqual(await colour("#tab-btn-general"), await colour("#tab-btn-glass"));
  await pickTheme(page, "light");
  assert.notEqual(
    await page.locator("#tab-btn-general").evaluate((el) => getComputedStyle(el).color),
    "rgb(34, 85, 204)",
  );
  await page.locator("#tab-btn-glass").click();
  assert.match(
    await page.locator("#slider-strength").evaluate((el) => getComputedStyle(el).backgroundImage),
    /gradient/,
  );
});

test("the columns of a sheet are in line", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await page.evaluate(() => {
    const preview = (content) => ({ file_type: "office", size: 0, modified: 1, content });
    window.previews = {
      "C:\\a.xlsx": preview("📊 Excel 工作表预览\n\n项目\t单价\n酒店\t260\n\t-1,200.5\n市内交通\t一人四十"),
      "C:\\b.docx": preview("甲方：\t张三\n第二行"),
    };
  });
  await input.fill("f x");
  await page.clock.runFor(180);
  await resolve([file("a.xlsx"), file("b.docx")]);
  await page.clock.runFor(80);
  const sheet = page.locator("#preview-content .preview-sheet");
  await sheet.waitFor();
  const cells = await sheet.evaluate((table) => [...table.rows].map((row) =>
    [...row.cells].map((cell) => [cell.textContent, cell.getBoundingClientRect().left, getComputedStyle(cell).textAlign])));
  assert.deepEqual(cells.map((row) => row.map(([text]) => text)),
    [["项目", "单价"], ["酒店", "260"], ["", "-1,200.5"], ["市内交通", "一人四十"]]);
  assert.equal(new Set(cells.map(([, second]) => second[1])).size, 1);
  assert.deepEqual(cells.map(([, second]) => second[2] === "right"), [false, true, true, false]);
  await input.press("ArrowDown");
  await page.clock.runFor(80);
  // A document stays text, also with tabs in it.
  await page.locator("#preview-content .preview-office", { hasText: "第二行" }).waitFor();
});

test("the theme previews at once and cancelling restores it", async (t) => {
  const { page } = await launcher(t);
  const theme = () => page.locator("html").getAttribute("data-theme");
  await page.locator("#settings-toggle").click();
  await pickTheme(page, "light");
  assert.equal(await theme(), "light");
  await page.locator("#settings-cancel").click();
  assert.equal(await theme(), "dark");
});

test("recorded hotkeys have the names Windows registers", async (t) => {
  const { page } = await launcher(t);
  await page.locator("#settings-toggle").click();
  const shown = page.locator("#shortcut-display");
  const record = async (init) => {
    await page.locator("#record-btn").click();
    await page.evaluate((init) => {
      document.body.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
    }, init);
    return shown.textContent();
  };
  const alt = { altKey: true };
  assert.equal(await record({ key: "@", code: "Digit2", ctrlKey: true, shiftKey: true }), "Ctrl+Shift+2");
  assert.equal(await record({ key: "?", code: "Slash", shiftKey: true, ...alt }), "Alt+Shift+/");
  assert.equal(await record({ key: "+", code: "NumpadAdd", ...alt }), "Alt+NumAdd");
  assert.equal(await record({ key: "z", code: "KeyZ", metaKey: true, ...alt }), "Alt+Win+Z");
  assert.equal(await record({ key: "Process", code: "KeyQ", ...alt }), "Alt+Q");
  assert.equal(await record({ key: "a", code: "KeyQ", ...alt }), "Alt+A");
  assert.equal(await record({ key: " ", code: "Space", ...alt }), "Alt+Space");
  assert.equal(await record({ key: "F9", code: "F9" }), "F9");
  // A key that cannot be used says so, and giving up brings the old one back.
  assert.equal(await record({ key: "x", code: "KeyX" }), "需含 Ctrl/Alt/Win");
  await page.locator("#record-btn").click();
  assert.equal(await shown.textContent(), "F9");
});

test("the hotkey in use can be recorded again", async (t) => {
  const { page, calls } = await launcher(t);
  await page.locator("#settings-toggle").click();
  const shown = page.locator("#shortcut-display");
  const press = () => page.evaluate(() => listeners["shortcut-pressed"]({ payload: "Alt+Space" }));
  await press();
  assert.equal(await shown.textContent(), "Ctrl+Alt+Space");
  await page.locator("#record-btn").click();
  await press();
  assert.equal(await shown.textContent(), "Alt+Space");
  assert.equal(await page.locator("#record-btn").textContent(), "录制");
  // Closing the settings stops the recording too.
  await page.locator("#record-btn").click();
  await page.locator("#settings-cancel").click();
  assert.deepEqual((await calls("record_shortcut")).map((c) => c.on), [true, false, true, false]);
});

test("the system theme follows Windows until another one is chosen", async (t) => {
  const { page, calls } = await launcher(t);
  const theme = () => page.locator("html").getAttribute("data-theme");
  await page.emulateMedia({ colorScheme: "light" });
  assert.equal(await theme(), "dark");
  await page.locator("#settings-toggle").click();
  await pickTheme(page, "system");
  assert.equal(await theme(), "light");
  await page.locator("#settings-save").click();
  assert.equal((await calls("update_settings"))[0].settings.theme, "system");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForFunction(() => document.documentElement.dataset.theme === "dark");
  await page.locator("#settings-toggle").click();
  assert.equal(await page.locator("#theme-select :checked").inputValue(), "system");
  await pickTheme(page, "light");
  await page.emulateMedia({ colorScheme: "light" });
  await page.emulateMedia({ colorScheme: "dark" });
  assert.equal(await theme(), "light");
});

test("the theme can follow what is behind the launcher", async (t) => {
  const { page, calls } = await launcher(t);
  const theme = () => page.locator("html").getAttribute("data-theme");
  const behind = (dark) =>
    page.evaluate((dark) => listeners["glass-backdrop"]({ payload: { dark } }), dark);
  await behind(false);
  assert.equal(await theme(), "dark", "only when chosen");
  await page.locator("#settings-toggle").click();
  await pickTheme(page, "backdrop");
  assert.equal(await theme(), "light", "what was seen last");
  await page.locator("#settings-save").click();
  assert.equal((await calls("update_settings"))[0].settings.theme, "backdrop");
  await behind(true);
  assert.equal(await theme(), "dark");
  await behind(false);
  assert.equal(await theme(), "light");
});

test("settings that cannot be applied stay open and say why", async (t) => {
  const { page, calls } = await launcher(t);
  await page.evaluate(() => { window.failures = { update_settings: "无法更改开机自启动：拒绝访问" }; });
  await page.locator("#settings-toggle").click();
  await page.locator("#settings-save").click();
  await page.getByText("保存失败：无法更改开机自启动：拒绝访问").waitFor();
  assert.deepEqual(await calls("hide"), []);
});

test("extra folders can be pasted as Explorer copies them", async (t) => {
  const { page, calls } = await launcher(t);
  for (const [typed, folders] of [
    ["D:\\Tools; E:\\Games", ["D:\\Tools", "E:\\Games"]],
    ['"D:\\My Tools"', ["D:\\My Tools"]],
    ['"D:\\Tools" "E:\\Games"', ["D:\\Tools", "E:\\Games"]],
    ["D:\\Tools；E:\\甲；乙", ["D:\\Tools", "E:\\甲；乙"]],
  ]) {
    await page.locator("#settings-toggle").click();
    await page.locator("#custom-dirs-input").fill(typed);
    await page.locator("#settings-save").click();
    assert.deepEqual((await calls("update_settings")).at(-1).settings.custom_app_dirs, folders);
  }
});

test("keywords promote a known app and do not duplicate a match or open an arbitrary path", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  await page.evaluate(() => listeners["apps-updated"]({ payload: [
    { name: "Adobe Photoshop 2025", path: "ps.lnk", target: "Photoshop.exe" },
    { name: "微信助手", path: "微信助手.lnk", target: "助手.exe" },
  ] }));
  await page.locator("#settings-toggle").click();
  const aliases = page.locator("#app-aliases");
  await aliases.fill("ps=Photoshop; ＰＳ=PowerShell");
  await page.locator("#settings-save").click();
  assert.equal((await calls("update_settings")).length, 0);
  assert.match(await page.locator("#settings-error").innerText(), /重复/);
  await aliases.fill("PS＝Adobe Photoshop 2025； wx=微信助手; bad=C:\\other.exe");
  await page.locator("#settings-save").click();
  assert.equal((await calls("update_settings"))[0].settings.app_aliases.ps, "Adobe Photoshop 2025");
  await input.fill("wx");
  await page.clock.runFor(180);
  await resolve([]);
  assert.deepEqual(await titles(), ["微信助手", "微信", ...webSearch("wx")]);
  await input.fill("bad");
  await page.clock.runFor(180);
  await resolve([]);
  assert.deepEqual(await titles(), webSearch("bad"));
  await input.fill("ｐｓ");
  await input.press("Enter");
  assert.deepEqual((await calls("launch_app")).map((c) => c.path), ["ps.lnk"]);
});

test("web suggestions can be disabled without disabling explicit searches or URLs", async (t) => {
  const { page, input, titles, calls, resolve } = await launcher(t);
  await page.locator("#settings-toggle").click();
  assert.equal(await page.locator("#web-fallback").isChecked(), true);
  await page.locator("#web-fallback + .slider").click();
  await page.locator("#settings-save").click();
  assert.equal((await calls("update_settings"))[0].settings.web_fallback, false);
  await input.fill("budget");
  await input.press("Enter");
  await resolve([]);
  assert.deepEqual(await calls("open_search"), []);
  assert.deepEqual(await titles(), []);
  await input.fill("github.com");
  await page.clock.runFor(180);
  await resolve([]);
  assert.deepEqual(await titles(), ["打开 github.com"]);
  await input.fill("budget");
  await input.press("Alt+Enter");
  assert.equal((await calls("open_search")).at(-1).url, "https://www.bing.com/search?q=budget");
  await page.locator("#settings-toggle").click();
  assert.equal(await page.locator("#web-fallback").isChecked(), false);
  await page.locator("#settings-reset").click();
  assert.equal(await page.locator("#web-fallback").isChecked(), true);
});

test("a pending Enter cannot cross a query change during the deeper scan", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  await input.fill("budget");
  await input.press("Enter");
  await resolve({ files: [], complete: false, stage: "nothing" });
  await page.waitForFunction(() => pending.length === 1);
  await input.fill("wx");
  await resolve([file("budget.txt")]);
  assert.deepEqual(await calls("open_search"), []);
  assert.deepEqual(await calls("open_file"), []);
  assert.deepEqual(await calls("launch_app"), []);
});

test("Tab never leaves the settings for the launcher behind them", async (t) => {
  const { page } = await launcher(t);
  await page.locator("#settings-toggle").click();
  for (const tab of ["general", "glass", "layout"]) {
    await page.locator(`#tab-btn-${tab}`).click();
    await page.keyboard.press("Shift+Tab");
    assert.equal(await page.evaluate(() => document.activeElement.id), "settings-save");
    await page.keyboard.press("Tab");
    assert.equal(await page.evaluate(() => document.activeElement.id), `tab-btn-${tab}`);
  }
});

test("saving changes nothing that was not changed", async (t) => {
  const { page, calls } = await launcher(t);
  const defaults = await page.evaluate(async () => {
    const { DEFAULT_GLASS_SETTINGS, GLASS_SETTINGS_KEYS } = await import("/js/glass.js");
    return Object.fromEntries(Object.entries(DEFAULT_GLASS_SETTINGS)
      .map(([key, value]) => [GLASS_SETTINGS_KEYS[key], value]));
  });
  await page.locator("#settings-toggle").click();
  await page.locator("#settings-save").click();
  assert.deepEqual((await calls("update_settings"))[0].settings.glass_settings, defaults);
  // 恢复本页默认 gives the same values.
  await page.locator("#settings-toggle").click();
  await page.locator("#tab-btn-glass").click();
  await page.locator("#slider-brightness").press("ArrowRight");
  await page.clock.runFor(1000);
  await page.locator("#settings-reset").click();
  await page.locator("#settings-save").click();
  assert.deepEqual((await calls("update_settings"))[1].settings.glass_settings, defaults);
});

test("the defaults come back for the open page only", async (t) => {
  const { page, calls } = await launcher(t);
  const value = (id) => page.locator(`#slider-${id}`).inputValue();
  const reset = page.locator("#settings-reset");
  await page.locator("#settings-toggle").click();
  await pickTheme(page, "light");
  await page.locator("#tab-btn-glass").click();
  const brightness = await value("brightness");
  await page.locator("#slider-brightness").press("ArrowRight");
  assert.notEqual(await value("brightness"), brightness);
  await page.locator("#tab-btn-layout").click();
  await page.locator("#slider-search-height").press("ArrowRight");
  await page.clock.runFor(1000);
  await page.locator("#tab-btn-glass").click();
  await reset.click();
  assert.deepEqual([await value("brightness"), await value("search-height")], [brightness, "47"]);
  await page.locator("#tab-btn-layout").click();
  await reset.click();
  assert.equal(await value("search-height"), "46");
  assert.equal(await page.locator("html").getAttribute("data-theme"), "light");
  await page.locator("#tab-btn-general").click();
  await reset.click();
  assert.equal(await page.locator("html").getAttribute("data-theme"), "dark");
  await page.locator("#settings-save").click();
  assert.equal((await calls("update_settings"))[0].settings.theme, "dark");
});

test("dragging a slider leaves only its own row over the launcher", async (t) => {
  const { page } = await launcher(t);
  await page.locator("#settings-toggle").click();
  await page.locator("#tab-btn-layout").click();
  await page.locator("#slider-search-height").press("ArrowRight");
  assert.equal(await page.locator("#val-search-height").textContent(), "47");
  assert.equal(await page.locator(".peek .peeking #slider-search-height").count(), 1);
  await page.clock.runFor(1000);
  assert.equal(await page.locator(".peek").count(), 0);
});

test("the notice goes once the program that held the hotkey is closed", async (t) => {
  const wanted = "Ctrl+Alt+Space";
  const { page } = await launcher(t, {
    shortcut: { wanted, active: "Ctrl+Shift+Space" },
    status: "Ctrl+Alt+Space 被占用，请用 Ctrl+Shift+Space",
  });
  await page.evaluate((wanted) => {
    window.shortcut = { wanted, active: wanted };
    return listeners["shortcut-works"]({});
  }, wanted);
  assert.match(await page.locator("#footer-status").textContent(), /共 \d+ 个应用$/);
});

test("a taken hotkey is named in the footer and in settings until it works", async (t) => {
  const wanted = "Ctrl+Alt+Space";
  const { page } = await launcher(t, {
    shortcut: { wanted, active: "Ctrl+Shift+Space" },
    status: "Ctrl+Alt+Space 被占用，请用 Ctrl+Shift+Space",
  });
  assert.equal(await page.locator("#footer-status").evaluate((el) => el.scrollWidth <= el.clientWidth), true);
  // An app refresh does not replace it with the app count.
  await appList(page, 2);
  assert.match(await page.locator("#footer-status").textContent(), /被占用/);
  await page.locator("#settings-toggle").click();
  assert.equal(await page.locator("#shortcut-notice").isVisible(), true);
  assert.equal(await page.locator("#shortcut-display").textContent(), wanted);
  await page.evaluate((wanted) => { window.shortcut = { wanted, active: wanted }; }, wanted);
  await page.locator("#settings-save").click();
  await page.locator("#footer-status").filter({ hasText: "设置已保存" }).waitFor({ state: "attached" });
  await page.locator("#settings-toggle").click();
  assert.equal(await page.locator("#shortcut-notice").isVisible(), false);
});

test("the glass plate lies under the selected row and goes with the list", async (t) => {
  const { page, input } = await launcher(t);
  const lens = page.locator("#selection-lens");
  await page.addStyleTag({ content: "* { transition: none !important; animation: none !important; }" });
  assert.equal(await lens.isVisible(), false);
  await input.fill("wx");
  await input.press("ArrowDown");
  const { x, y, height } = await lens.boundingBox();
  const row = await page.locator(".result-item.selected").boundingBox();
  assert.deepEqual([x, y, height], [row.x, row.y, row.height]);
  await input.fill("");
  assert.equal(await lens.isVisible(), false);
});

test("the home page shows as many rows of apps as fit", async (t) => {
  const { page } = await launcher(t);
  const cards = () => page.locator(".recent-card").count();
  await appList(page, 20);
  assert.equal(await cards(), 12);
  assert.match(await page.locator("#footer-status").textContent(), /共 20 个应用$/);
  assert.ok(await page.locator("#results-left-col").evaluate((e) => e.scrollHeight <= e.clientHeight));
  await page.locator("#settings-toggle").click();
  await page.locator("#tab-btn-layout").click();
  const slider = (name, value) => page.locator(`#slider-${name}`).fill(value);
  const fits = () => page.locator("#results-left-col").evaluate((e) => e.scrollHeight <= e.clientHeight);
  for (const height of ["280", "303", "210"]) {
    await slider("results-height", height);
    await page.waitForTimeout(50);
    assert.ok(await fits(), height);
  }
  await slider("results-height", "327");
  await page.waitForFunction(() => document.querySelectorAll(".recent-card").length === 12);
  // The search bar takes a moment to get to its new place, and back.
  await slider("search-offset", "150");
  await page.waitForFunction(() => document.querySelectorAll(".recent-card").length === 4);
  await slider("search-offset", "10");
  await page.waitForFunction(() => document.querySelectorAll(".recent-card").length === 12);
});

test("previews tell the size of a picture and list an archive with icons", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await page.evaluate(() => {
    window.previews = {
      "C:\\a.png": { file_type: "image", content: "asset", size: 2048, modified: 0 },
      "C:\\b.zip": {
        file_type: "archive", size: 2048, modified: 0,
        content: "📦 ZIP 压缩包 · 共 3 项 · 大小 2.0 KB\n\n📁 图/\n📄 a (1).txt  (1.5 KB)\n📄 空.txt  (—)\n\n… 另有 1 项未显示",
      },
    };
    const canvas = Object.assign(document.createElement("canvas"), { width: 30, height: 20 });
    window.iconFiles = { "C:\\a.png": canvas.toDataURL() };
  });
  await input.fill("f x");
  await page.clock.runFor(180);
  await resolve([file("a.png"), file("b.zip")]);
  await page.clock.runFor(80);
  await page.locator("#preview-meta", { hasText: /^30 × 20 · 2\.0 KB$/ }).waitFor();
  await input.press("ArrowDown");
  await page.clock.runFor(80);
  const entries = page.locator("#preview-content li");
  await entries.first().waitFor();
  assert.deepEqual(await entries.evaluateAll((all) => all.map((entry) =>
    [!!entry.querySelector("svg"), ...[...entry.querySelectorAll("span")].map((s) => s.textContent)])),
    [[false, "ZIP 压缩包 · 共 3 项"], [true, "图/"], [true, "a (1).txt", "1.5 KB"], [true, "空.txt", "—"], [false, "… 另有 1 项未显示"]]);
});

test("a picture that lands in the preview leaves nothing behind", async (t) => {
  const { page, input, resolve } = await launcher(t);
  await page.evaluate(() => {
    window.previews = { "C:\\a.png": { file_type: "image", content: "asset", size: 1, modified: 0 } };
    const canvas = Object.assign(document.createElement("canvas"), { width: 300, height: 200 });
    window.iconFiles = { "C:\\a.png": canvas.toDataURL() };
    window.flights = 0;
    const animate = Element.prototype.animate;
    // Held in the air, until the test lets it land.
    Element.prototype.animate = function (...args) {
      flights++;
      const animation = animate.apply(this, args);
      animation.pause();
      return (window.flying = animation);
    };
  });
  await page.addStyleTag({ content: ".result-item { animation: none !important; }" });
  const picture = page.locator("#preview-content img");
  const copy = page.locator(".flying-picture");
  await input.fill("f x");
  await page.clock.runFor(180);
  await resolve([file("a.png"), file("b.txt")]);
  await page.clock.runFor(80);
  await copy.waitFor();
  // It starts on the icon of its row.
  const icon = await page.locator(".result-item.selected .result-icon").boundingBox();
  const start = await copy.boundingBox();
  assert.ok(Math.abs(start.y + start.height / 2 - icon.y - icon.height / 2) < 1);
  await page.evaluate(() => flying.finish());
  await copy.waitFor({ state: "detached" });
  assert.equal(await picture.isVisible(), true);
  // Another file ends a flight at once.
  await input.press("ArrowDown");
  await page.clock.runFor(80);
  await page.locator(".preview-text").waitFor();
  await input.press("ArrowUp");
  await page.clock.runFor(80);
  await copy.waitFor();
  await input.press("ArrowDown");
  await page.clock.runFor(80);
  await page.locator(".preview-text").waitFor();
  assert.equal(await copy.count(), 0);
  assert.equal(await page.evaluate(() => flights), 2);
});

test("the window is wider from the first preview to the end of the search", async (t) => {
  const { page, input, calls, resolve } = await launcher(t);
  const widths = async () => (await calls("set_preview_room")).map((call) => call.wide);
  await input.fill("wx");
  assert.deepEqual(await widths(), []);
  await page.clock.runFor(180);
  await resolve([file("wx.txt")]);
  const list = page.locator("#results-left-col");
  for (const key of ["ArrowDown", "ArrowDown"]) await input.press(key);
  await page.clock.runFor(80);
  await page.locator("#preview-panel.active").waitFor();
  assert.deepEqual(await widths(), [true]);
  // The room goes to the preview; the list keeps its place.
  const before = await list.boundingBox();
  await page.setViewportSize({ width: 860, height: 450 });
  assert.deepEqual(await list.boundingBox(), before);
  await input.press("ArrowUp");
  assert.deepEqual(await widths(), [true]);
  await input.fill("");
  assert.deepEqual(await widths(), [true, false]);
});
