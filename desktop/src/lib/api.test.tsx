import { describe, expect, it, beforeEach } from "vitest";
import { act, render } from "@testing-library/react";
import {
  acceptSnapshot,
  blockNavigation,
  navigate,
  resetWorkspaceForTests,
  useWorkspaceSelector,
} from "./api";
import type { Snapshot } from "./model";

function makeSnapshot(revision: number, downloaded = 0): Snapshot {
  return {
    revision,
    queueRevision: 1,
    historyRevision: 1,
    tasks: [
      {
        id: "t1",
        filename: "app.zip",
        url: "https://github.com/o/r/releases/download/v1/app.zip",
        directory: "C:\\Downloads",
        status: "downloading",
        downloaded,
        total: 1000,
        speed: 100,
        eta: 5,
        route: "GitHub 直连",
        verification: "pending",
        error: null,
        finalPath: null,
        createdAt: 1,
        revision,
      },
    ],
    totalTasks: 1,
    completedTasks: 0,
    lastDirectory: null,
    settings: {
      limitKib: 0,
      closeToTray: false,
      autoCheck: false,
      backgroundCompletionNotice: true,
      watchIntervalMs: 21600000,
      watchNotifications: true,
      watchAutoDownload: false,
      watchIncludePrerelease: false,
      watchAssetMode: 0,
      watchAssetPattern: "",
      logEnabled: true,
      reduceMotion: false,
      autoMatchPlatform: true,
    },
    favorites: [],
    error: null,
    watchState: { repositories: {} },
    checking: { active: false, total: 0, done: 0, current: null },
    notices: [],
    diagnostics: [],
    diagnosing: false,
    apiStatus: {
      remaining: null,
      limit: null,
      resetAt: null,
      source: null,
      error: null,
    },
  };
}

describe("workspace store and selector slicing", () => {
  beforeEach(() => {
    resetWorkspaceForTests();
  });

  it("defers navigation while blocked and applies the last requested view", () => {
    let currentView = "";
    function Probe() {
      currentView = useWorkspaceSelector((w) => w.view);
      return null;
    }
    render(<Probe />);
    expect(currentView).toBe("queue");
    const release = blockNavigation();
    act(() => {
      navigate("new");
      navigate("settings");
    });
    expect(currentView).toBe("queue");
    act(() => {
      release();
    });
    expect(currentView).toBe("settings");
  });

  it("skips re-renders when unrelated download progress ticks arrive", () => {
    let renders = 0;
    let limitKib = -1;
    function SettingsSliceProbe() {
      renders += 1;
      const slice = useWorkspaceSelector((w) => ({
        limitKib: w.snapshot?.settings.limitKib ?? 0,
      }));
      limitKib = slice.limitKib;
      return null;
    }
    render(<SettingsSliceProbe />);
    expect(renders).toBe(1);

    act(() => acceptSnapshot(makeSnapshot(1, 100)));
    // settings.limitKib 未变化（仍为 0），不应触发重渲染
    expect(renders).toBe(1);
    expect(limitKib).toBe(0);

    act(() => acceptSnapshot(makeSnapshot(2, 500)));
    act(() => acceptSnapshot(makeSnapshot(3, 900)));
    expect(renders).toBe(1);

    const updated = makeSnapshot(4, 900);
    updated.settings.limitKib = 512;
    act(() => acceptSnapshot(updated));
    expect(renders).toBe(2);
    expect(limitKib).toBe(512);
  });

  it("keeps non-task references stable across fresh IPC payloads", () => {
    let renders = 0;
    function Probe() {
      useWorkspaceSelector(({ snapshot }) => ({
        settings: snapshot?.settings,
        favorites: snapshot?.favorites,
        watch: snapshot?.watchState,
        diagnostics: snapshot?.diagnostics,
        notices: snapshot?.notices,
      }));
      renders++;
      return null;
    }
    act(() => acceptSnapshot(makeSnapshot(1)));
    render(<Probe />);
    act(() => acceptSnapshot(makeSnapshot(2, 100)));
    expect(renders).toBe(1);
    const changed = makeSnapshot(3, 200);
    changed.settings.network = { proxyMode: "system", proxyUrl: "" };
    act(() => acceptSnapshot(changed));
    expect(renders).toBe(2);
  });

  it("ignores duplicate or stale snapshot revisions", () => {
    let rev = 0;
    let renders = 0;
    function RevProbe() {
      renders += 1;
      rev = useWorkspaceSelector((w) => w.snapshot?.revision ?? 0);
      return null;
    }
    render(<RevProbe />);
    act(() => acceptSnapshot(makeSnapshot(5, 100)));
    expect(rev).toBe(5);
    const afterFirst = renders;
    act(() => acceptSnapshot(makeSnapshot(5, 200)));
    act(() => acceptSnapshot(makeSnapshot(4, 300)));
    expect(rev).toBe(5);
    expect(renders).toBe(afterFirst);
  });
});
