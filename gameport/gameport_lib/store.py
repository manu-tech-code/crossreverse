"""On-disk layout and persistence for GamePort.

~/Library/Application Support/GamePort/   (override with GAMEPORT_HOME)
    config.json          global settings (runtime path, DXVK path)
    games/<id>.json      one record per game
    bottles/<bottle>/    one Wine prefix ("bottle") per game by default
~/Library/Logs/GamePort/<id>.log
"""

import json
import os
import re

HOME = os.path.expanduser("~")


def home_dir():
    return os.environ.get("GAMEPORT_HOME") or os.path.join(
        HOME, "Library", "Application Support", "GamePort")


def bottles_dir():
    return os.path.join(home_dir(), "bottles")


def games_dir():
    return os.path.join(home_dir(), "games")


def logs_dir():
    if os.environ.get("GAMEPORT_HOME"):
        return os.path.join(home_dir(), "logs")
    return os.path.join(HOME, "Library", "Logs", "GamePort")


def apps_dir():
    return os.environ.get("GAMEPORT_APPS") or os.path.join(HOME, "Applications", "GamePort")


def slugify(text):
    s = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return s or "game"


def _read(path, default):
    try:
        with open(path) as f:
            return json.load(f)
    except FileNotFoundError:
        return default


def _write(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(data, f, indent=2, sort_keys=True)
        f.write("\n")
    os.replace(tmp, path)


def load_config():
    return _read(os.path.join(home_dir(), "config.json"), {})


def save_config(cfg):
    _write(os.path.join(home_dir(), "config.json"), cfg)


DEFAULT_GAME = {
    "backend": "auto",       # auto | d3dmetal | dxvk | wined3d
    "hud": False,            # Metal performance HUD
    "retina": False,         # Wine Mac driver retina mode
    "avx": True,             # ask Rosetta to advertise AVX/AVX2
    "args": [],
    "env": {},
    "windows_version": "win10",
    "autoclick": None,       # {"window", "button", "pick"}: auto-confirm a startup dialog
}


def game_path(game_id):
    return os.path.join(games_dir(), game_id + ".json")


def load_game(game_id):
    data = _read(game_path(game_id), None)
    if data is None:
        raise KeyError(game_id)
    merged = dict(DEFAULT_GAME)
    merged.update(data)
    return merged


def save_game(game):
    _write(game_path(game["id"]), game)


def delete_game(game_id):
    try:
        os.remove(game_path(game_id))
    except FileNotFoundError:
        pass


def list_games():
    try:
        names = sorted(os.listdir(games_dir()))
    except FileNotFoundError:
        return []
    out = []
    for n in names:
        if n.endswith(".json"):
            try:
                out.append(load_game(n[:-5]))
            except (KeyError, ValueError):
                pass
    return out
