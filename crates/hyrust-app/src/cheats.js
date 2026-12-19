/* Hyrust's cheat panel for RPG Maker MV and MZ games. Alt+C opens it.
 *
 * Hyrust puts this file in a game's js folder when Play is pressed, with one
 * line in index.html, and takes both out when the setting is off. It only
 * changes the game while it runs: nothing of its own goes into saves, only
 * the values the player sets.
 *
 * Old games run in Chromium 41, so: no arrow functions, let, classes, grid,
 * CSS variables or shadow roots here.
 */
(function () {
  "use strict";
  if (window.__hyrustCheats) return;

  var MOST_ROWS = 150;
  var state = { noclip: false, noEncounters: false, oneHit: false, alwaysHit: false, alwaysCrit: false, dodge: false, speed: 0, exp: 1, gold: 1, pace: 1, locks: {}, vars: {}, held: {} };
  var open = false, host = null, body = null, tab = "cheats", typed = {}, kind = "items", who = 0, showSkills = false, storeKey = "", said = "", losing = false;

  window.__hyrustCheats = { state: state, isOpen: function () { return open; }, toggle: toggle };

  // ---------------------------------------------------------------- kept between plays

  function load() {
    storeKey = "hyrust-cheats:" + (window.$dataSystem ? $dataSystem.gameTitle : "");
    try {
      var kept = JSON.parse(localStorage.getItem(storeKey) || "{}");
      for (var k in state) if (kept[k] !== undefined && typeof kept[k] === typeof state[k]) state[k] = kept[k];
    } catch (e) { /* nothing kept */ }
  }
  function keep() {
    try { localStorage.setItem(storeKey, JSON.stringify(state)); } catch (e) { /* not kept */ }
  }

  // ---------------------------------------------------------------- the game

  function wrap(on, name, make) {
    if (on && typeof on[name] === "function") on[name] = make(on[name]);
  }
  function playing() {
    // the title screen has a party ready too, but no map yet
    return !!(window.$gameParty && window.$gameMap && window.$gameVariables && $gameMap.mapId() > 0 && $gameParty._actors && $gameParty._actors.length);
  }
  /* What a locked value is held at, or null when it is not locked. */
  function held(battler, key) {
    if (!battler || !battler.isActor || !battler.isActor()) return null;
    var lock = state.locks[battler.actorId()];
    if (!lock || lock[key] === undefined || lock[key] === null) return null;
    // losing on purpose: health locks come back after the battle
    if (losing && key === "hp") return null;
    var most = key === "hp" ? battler.mhp : key === "mp" ? battler.mmp : battler.maxTp();
    return lock[key] === "max" ? most : Math.max(key === "hp" ? 1 : 0, Math.min(Number(lock[key]) || 0, most));
  }
  function ours(battler) { return !!(battler && battler.isActor && battler.isActor()); }

  function hook() {
    ["hp", "mp", "tp"].forEach(function (key) {
      wrap(Game_BattlerBase.prototype, "set" + key.charAt(0).toUpperCase() + key.slice(1), function (was) {
        return function (value) {
          var at = held(this, key);
          return was.call(this, at === null ? value : at);
        };
      });
    });
    // effects that kill outright do not go through hp
    wrap(Game_Battler.prototype, "addState", function (was) {
      return function (id) {
        if (id === this.deathStateId() && held(this, "hp") !== null) return;
        return was.apply(this, arguments);
      };
    });
    // the engine's own walk-through-anything, meant for testing a game
    wrap(Game_Player.prototype, "isDebugThrough", function (was) {
      return function () { return state.noclip || was.call(this); };
    });
    wrap(Game_Player.prototype, "canEncounter", function (was) {
      return function () { return !state.noEncounters && was.call(this); };
    });
    wrap(Game_Player.prototype, "realMoveSpeed", function (was) {
      return function () { return was.call(this) + state.speed; };
    });
    wrap(Game_Action.prototype, "executeDamage", function (was) {
      return function (target, value) {
        var item = this.item(), type = item && item.damage ? item.damage.type : 0;
        if (state.oneHit && ours(this.subject()) && target.isEnemy() && (type === 1 || type === 5)) value = Math.max(value, target.hp);
        return was.call(this, target, value);
      };
    });
    wrap(Game_Action.prototype, "itemHit", function (was) {
      return function () { return state.alwaysHit && ours(this.subject()) ? 1 : was.apply(this, arguments); };
    });
    wrap(Game_Action.prototype, "itemEva", function (was) {
      return function (target) {
        if (state.alwaysHit && ours(this.subject())) return 0;
        if (state.dodge && ours(target) && !ours(this.subject())) return 1;
        return was.apply(this, arguments);
      };
    });
    wrap(Game_Action.prototype, "itemCri", function (was) {
      return function () { return state.alwaysCrit && ours(this.subject()) ? 1 : was.apply(this, arguments); };
    });
    wrap(Game_Troop.prototype, "expTotal", function (was) {
      return function () { return was.call(this) * state.exp; };
    });
    wrap(Game_Troop.prototype, "goldTotal", function (was) {
      return function () { return was.call(this) * state.gold; };
    });
    wrap(Game_Variables.prototype, "setValue", function (was) {
      return function (id, value) { return was.call(this, id, state.vars[id] !== undefined ? state.vars[id] : value); };
    });
    pace();
    // the game waits while the panel is open; locks are kept up otherwise
    wrap(SceneManager, "updateScene", function (was) {
      return function () {
        if (open) return;
        was.apply(this, arguments);
        try { hold(); } catch (e) { /* between two scenes */ }
      };
    });
  }

  /* How fast the game runs: more or fewer of its steps for the same time.
   * Each step reads the keys anew, so a press still counts once. */
  function pace() {
    var rest = 0;
    function steps(n) {
      rest += n * state.pace;
      var now = Math.floor(rest + 1e-9);
      rest -= now;
      return now;
    }
    if (typeof SceneManager.determineRepeatNumber === "function") {
      // MZ
      wrap(SceneManager, "determineRepeatNumber", function (was) {
        return function () { return steps(was.apply(this, arguments)); };
      });
    } else if (typeof SceneManager._deltaTime === "number") {
      // MV: the length of a step, which its loop counts by
      var step = SceneManager._deltaTime;
      wrap(SceneManager, "updateMain", function (was) {
        return function () {
          SceneManager._deltaTime = step / state.pace;
          return was.apply(this, arguments);
        };
      });
    } else {
      wrap(SceneManager, "updateScene", function (was) {
        return function () { for (var n = steps(1); n > 0; n--) was.apply(this, arguments); };
      });
    }
  }
  function setPace(text) {
    var n = Number(String(text).replace(",", ".").replace(/x\s*$/i, ""));
    if (isFinite(n) && n > 0) state.pace = Math.max(0.1, Math.min(n, 20));
  }

  /* Costs and some effects write a value without its setter. */
  function hold() {
    if (!playing()) return;
    if (losing && !$gameParty.inBattle()) losing = false;
    for (var id in state.locks) {
      var actor = $gameActors._data[id];
      if (!actor) continue;
      var changed = false;
      ["hp", "mp", "tp"].forEach(function (key) {
        var at = held(actor, key);
        if (at !== null && actor["_" + key] !== at) {
          actor["_" + key] = at;
          changed = true;
        }
      });
      if (held(actor, "hp") !== null && actor.isStateAffected(actor.deathStateId())) {
        actor.removeState(actor.deathStateId());
        changed = true;
      }
      if (changed) actor.refresh();
    }
    for (var h in state.held) {
      if (h === "gold") {
        $gameParty._gold = state.held.gold;
        continue;
      }
      var of = h.split(":"), item = { items: $dataItems, weapons: $dataWeapons, armors: $dataArmors }[of[0]][of[1]];
      if (item && $gameParty.numItems(item) !== state.held[h]) $gameParty.gainItem(item, state.held[h] - $gameParty.numItems(item), false);
    }
    for (var v in state.vars) if ($gameVariables._data[v] !== state.vars[v]) $gameVariables.setValue(Number(v), state.vars[v]);
  }

  function setParam(actor, id, want) {
    // rates from equipment and traits multiply what is added
    for (var i = 0; i < 6 && actor.param(id) !== want; i++) {
      var before = actor.param(id);
      actor.addParam(id, want - before);
      if (actor.param(id) === before) break;
    }
    actor.refresh();
  }
  function setLevel(actor, level) {
    actor.changeLevel(Math.max(1, Math.min(level, actor.maxLevel())), false);
  }
  function plain(text) {
    return String(text === undefined || text === null ? "" : text).replace(/[\\\x1b][A-Za-z]+\[[^\]]*\]/g, "").replace(/[\\\x1b][{}.|!><^$]/g, "").trim();
  }
  function whole(text) {
    var n = Math.round(Number(text));
    return isFinite(n) ? n : null;
  }

  // ---------------------------------------------------------------- drawing

  var CSS =
    "#hyc{position:fixed;left:0;top:0;right:0;bottom:0;z-index:2147483000;display:none;-webkit-box-align:center;align-items:center;justify-content:center;background:rgba(5,6,10,.55);font:13px/1.4 'Segoe UI',system-ui,sans-serif;color:#ecedf5;text-align:left;cursor:default}" +
    "#hyc *{box-sizing:border-box;font-family:inherit;-webkit-user-select:none;user-select:none}" +
    "#hyc .box{width:620px;max-width:96%;height:600px;max-height:94%;display:flex;flex-direction:column;background:#12131a;border:1px solid #34364a;border-radius:16px;overflow:hidden;box-shadow:0 18px 60px rgba(0,0,0,.6)}" +
    "#hyc .top{display:flex;align-items:center;padding:12px 14px 10px 18px;flex:none}" +
    "#hyc .top b{font-size:16px;flex:1}" +
    "#hyc .tabs{display:flex;flex-wrap:wrap;padding:0 14px 6px;flex:none;border-bottom:1px solid #262838}" +
    "#hyc .tabs button,#hyc .wrap button{margin:0 6px 6px 0}#hyc .wrap{margin-bottom:4px}" +
    "#hyc ::-webkit-scrollbar{width:12px}#hyc ::-webkit-scrollbar-track{background:transparent}#hyc ::-webkit-scrollbar-thumb{background:#3c3f57;border:3px solid #12131a;border-radius:99px}" +
    "#hyc .in{flex:1;overflow-y:auto;padding:12px 16px 16px;min-height:0}" +
    "#hyc button{background:#262838;border:1px solid #3c3f57;color:#ecedf5;border-radius:99px;padding:6px 13px;margin:0 0 0 6px;font-size:12.5px;font-weight:600;cursor:pointer;outline:none}" +
    "#hyc button:hover{background:#313449}#hyc button:focus{border-color:#8fb56a}" +
    "#hyc button.on{background:linear-gradient(90deg,#6f9150,#3f8f63);border-color:#7fa860}" +
    "#hyc button:disabled{opacity:.4;cursor:default}" +
    "#hyc .card{background:#1b1c26;border:1px solid #2b2d3e;border-radius:12px;padding:12px 14px;margin:0 0 10px}" +
    "#hyc .card>h4{margin:0 0 8px;font-size:13px}" +
    "#hyc .row{display:flex;align-items:center;min-height:38px;padding:3px 0}" +
    "#hyc .row .name{flex:1;min-width:0;padding-right:10px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}" +
    "#hyc .row small,#hyc .note{color:#9a9db3;font-size:12px}" +
    "#hyc .row small{display:block;white-space:normal}" +
    "#hyc .note{margin:2px 0 8px}" +
    "#hyc input{background:#0e0f15;border:1px solid #3c3f57;color:#ecedf5;border-radius:9px;padding:6px 9px;font-size:13px;width:92px;margin:0 0 0 6px;outline:none;-webkit-user-select:text;user-select:text}" +
    "#hyc input:focus{border-color:#8fb56a}#hyc input.wide{width:100%;margin:0 0 10px}" +
    "#hyc .sw{flex:none;width:42px;height:24px;padding:0;margin:0;border-radius:99px;position:relative}" +
    "#hyc .sw:after{content:'';position:absolute;top:3px;left:3px;width:16px;height:16px;border-radius:99px;background:#9a9db3}" +
    "#hyc .sw.on:after{left:21px;background:#fff}" +
    "#hyc .wrap{display:flex;flex-wrap:wrap}" +
    "#hyc .stat{width:33%;display:flex;align-items:center;padding:3px 0}#hyc .stat span{width:74px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:#b9bccf;font-size:12px}#hyc .stat input{width:84px}" +
    "#hyc-tip{position:fixed;right:14px;top:14px;z-index:2147483000;background:#12131a;border:1px solid #34364a;border-radius:99px;padding:8px 16px;font:600 13px 'Segoe UI',sans-serif;color:#ecedf5;pointer-events:none}";

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    for (var i = 3; i < arguments.length; i++) if (arguments[i]) e.appendChild(arguments[i]);
    return e;
  }
  function button(text, act, on, off) {
    var b = el("button", on ? "on" : "", text);
    b.type = "button";
    b.disabled = !!off;
    b.onclick = act;
    return b;
  }
  /* Something the player changes: done, kept, and the page drawn again. */
  function doing(act) {
    return function () {
      said = "";
      try { act.apply(this, arguments); } catch (e) { said = "That did not work in this game: " + (e && e.message ? e.message : e); }
      keep();
      draw();
    };
  }
  function input(value, set, cls) {
    var i = el("input", cls);
    i.type = "text";
    i.value = value;
    i.onchange = doing(function () { set(i.value); });
    return i;
  }
  function row(name, small) {
    var n = el("div", "name", name);
    if (small) n.appendChild(el("small", "", small));
    var r = el("div", "row", undefined, n);
    for (var i = 2; i < arguments.length; i++) if (arguments[i]) r.appendChild(arguments[i]);
    return r;
  }
  function flag(key) {
    return button("", doing(function () { state[key] = !state[key]; }), state[key]);
  }
  function toggleRow(key, name, small) {
    var b = flag(key);
    b.className += " sw";
    b.setAttribute("aria-label", name);
    return row(name, small, b);
  }
  function choices(key, options, say) {
    return options.map(function (o) { return button(say(o), doing(function () { state[key] = o; }), state[key] === o); });
  }
  function card(title) {
    var c = el("div", "card", undefined, title ? el("h4", "", title) : null);
    for (var i = 1; i < arguments.length; i++) if (arguments[i]) c.appendChild(arguments[i]);
    return c;
  }
  /* A box to search in; the list under it is drawn again as it is typed. */
  function finder(hint, list) {
    var box = el("input", "wide"), under = el("div");
    box.type = "text";
    box.placeholder = hint;
    box.value = typed[tab] || "";
    var fill = function () {
      under.textContent = "";
      var all = list(box.value.trim().toLowerCase());
      all.slice(0, MOST_ROWS).forEach(function (make) { under.appendChild(make()); });
      if (!all.length) under.appendChild(el("div", "note", "Nothing found."));
      if (all.length > MOST_ROWS) under.appendChild(el("div", "note", "The first " + MOST_ROWS + " of " + all.length + " are shown. Type to find the others."));
    };
    box.oninput = function () { typed[tab] = box.value; fill(); };
    fill();
    var c = card("", box, under);
    return c;
  }

  // ---------------------------------------------------------------- pages

  function pageCheats(p) {
    var battle = $gameParty.inBattle();
    p.appendChild(card("Game",
      row.apply(null, ["Game speed", "1 is normal, 2 is twice as fast, 0.5 is half. From 0.1 to 20", input(state.pace, setPace)].concat([0.5, 1, 2, 3].map(function (o) {
        return button(o + "x", doing(function () { state.pace = o; }), state.pace === o);
      }))),
      goldRow(),
      row("Save the game", battle ? "Not during a battle" : "Also where the game does not let you", button("Save\u2026", function () { toggle(); SceneManager.push(Scene_Save); }, false, battle || !(SceneManager._scene instanceof Scene_Map)))));
    p.appendChild(card("Walking around",
      toggleRow("noclip", "No clip", "Walk through walls, people and water"),
      toggleRow("noEncounters", "No random battles"),
      row.apply(null, ["Walking speed", ""].concat(choices("speed", [0, 1, 2], function (o) { return o ? "+" + o : "Normal"; })))));
    p.appendChild(card("Battles",
      toggleRow("oneHit", "One hit kills", "Any hit that does damage defeats the enemy"),
      toggleRow("alwaysHit", "Always hit"),
      toggleRow("alwaysCrit", "Always critical"),
      toggleRow("dodge", "Dodge every physical attack"),
      row.apply(null, ["Experience", ""].concat(choices("exp", [1, 2, 5, 10], function (o) { return o + "x"; }))),
      row.apply(null, ["Gold from battles", ""].concat(choices("gold", [1, 2, 5, 10], function (o) { return o + "x"; }))),
      row("This battle", !battle ? "Only while a battle is on" : BattleManager._canLose ? "The story goes on if you lose this one" : "Losing this one is a game over",
        button("Win", function () {
          toggle();
          $gameTroop.aliveMembers().forEach(function (e) { e.result().clear(); e.setHp(0); e.refresh(); e.performCollapse(); });
          BattleManager.checkBattleEnd();
        }, false, !battle),
        button("Lose", function () {
          toggle();
          losing = true;
          $gameParty.battleMembers().forEach(function (a) {
            a.result().clear();
            a.setHp(0);
            a.refresh();
            if (a.isAlive()) a.addNewState(a.deathStateId());
            a.performCollapse();
          });
          BattleManager.checkBattleEnd();
        }, false, !battle),
        button("Leave", function () { toggle(); BattleManager.processAbort(); }, false, !battle || !BattleManager.processAbort))));
    p.appendChild(card("Everyone",
      row("Heal everyone", "", button("Heal", doing(function () { $gameParty.members().forEach(function (a) { a.recoverAll(); }); }))),
      row("Max and lock everyone's " + valueName("hp") + ", " + valueName("mp") + " and " + valueName("tp"), "",
        button("Lock all", doing(function () { $gameParty.allMembers().forEach(function (a) { state.locks[a.actorId()] = { hp: "max", mp: "max", tp: "max" }; }); hold(); })),
        button("Unlock all", doing(function () { state.locks = {}; })))));
  }

  function goldRow() {
    var locked = state.held.gold !== undefined, set = function (n) {
      n = Math.max(0, Math.min(n, $gameParty.maxGold()));
      if (locked) state.held.gold = n;
      $gameParty._gold = n;
    };
    var unit = plain($dataSystem.currencyUnit);
    return row(unit ? "Gold (" + unit + ")" : "Gold", locked ? "Stays at this whatever you buy" : "",
      input($gameParty.gold(), function (v) { var n = whole(v); if (n !== null) set(n); }),
      button("Max", doing(function () { set($gameParty.maxGold()); })),
      lockButton("gold", function () { return $gameParty.gold(); }));
  }
  function lockButton(key, now) {
    var locked = state.held[key] !== undefined;
    return button(locked ? "Locked" : "Lock", doing(function () { if (locked) delete state.held[key]; else state.held[key] = now(); }), locked);
  }

  function valueName(key) {
    return plain(key === "hp" ? TextManager.hpA : key === "mp" ? TextManager.mpA : TextManager.tpA) || key.toUpperCase();
  }

  function pageParty(p) {
    var members = $gameParty.allMembers();
    if (who >= members.length) who = 0;
    var actor = members[who], id = actor.actorId();
    p.appendChild(el.apply(null, ["div", "wrap", undefined].concat(members.map(function (a, i) {
      return button(plain(a.name()) || "No name", function () { who = i; draw(); }, i === who);
    }))));
    var lock = state.locks[id] || {};
    var rows = ["hp", "mp", "tp"].map(function (key) {
      var most = key === "hp" ? actor.mhp : key === "mp" ? actor.mmp : actor.maxTp(), locked = lock[key] !== undefined && lock[key] !== null;
      var set = function (value) {
        if (locked) (state.locks[id] = lock)[key] = value;
        actor["set" + key.charAt(0).toUpperCase() + key.slice(1)](value === "max" ? most : value);
      };
      return row(valueName(key), "of " + most,
        input(actor[key], function (v) { var n = whole(v); if (n !== null) set(Math.max(0, Math.min(n, most))); }),
        button("Max", doing(function () { set("max"); })),
        button(locked ? "Locked" : "Lock", doing(function () {
          if (locked) delete lock[key];
          else lock[key] = actor[key] >= most ? "max" : actor[key];
          state.locks[id] = lock;
          if (!Object.keys(lock).length) delete state.locks[id];
        }), locked));
    });
    var c = card(plain(actor.name()),
      row("Level", "up to " + actor.maxLevel(), input(actor.level, function (v) { var n = whole(v); if (n !== null) setLevel(actor, n); }), button("Max", doing(function () { setLevel(actor, actor.maxLevel()); }))));
    rows.forEach(function (r) { c.appendChild(r); });
    c.appendChild(row("Heal and clear states", "", button("Heal", doing(function () { actor.recoverAll(); }))));
    p.appendChild(c);
    var stats = el("div", "wrap");
    for (var n = 0; n < 8; n++) (function (n) {
      var name = plain(TextManager.param(n)) || "Stat " + (n + 1);
      var s = el("span", "", name);
      s.title = name;
      stats.appendChild(el("div", "stat", undefined, s, input(actor.param(n), function (v) { var x = whole(v); if (x !== null) setParam(actor, n, Math.max(0, x)); })));
    })(n);
    p.appendChild(card("Stats", stats, el("div", "note", "The game has its own highest value for each stat.")));
    p.appendChild(el("div", "wrap", undefined, button(showSkills ? "Hide skills" : "Show skills", function () { showSkills = !showSkills; draw(); }, showSkills)));
    if (showSkills) p.appendChild(finder("Find a skill", function (text) {
      return found($dataSkills, text).map(function (skill) {
        return function () {
          var has = actor.isLearnedSkill(skill.id);
          return row(plain(skill.name), plain(skill.description), button(has ? "Known" : "Learn", doing(function () { if (has) actor.forgetSkill(skill.id); else actor.learnSkill(skill.id); }), has));
        };
      });
    }));
  }

  function found(all, text) {
    return (all || []).filter(function (x) {
      return x && plain(x.name) && (!text || plain(x.name).toLowerCase().indexOf(text) >= 0 || plain(x.description).toLowerCase().indexOf(text) >= 0 || String(x.id) === text);
    });
  }

  function pageItems(p) {
    var kinds = { items: ["Items", $dataItems], weapons: ["Weapons", $dataWeapons], armors: ["Armor", $dataArmors] };
    p.appendChild(el.apply(null, ["div", "wrap", undefined].concat(Object.keys(kinds).map(function (k) {
      return button(kinds[k][0], function () { kind = k; draw(); }, kind === k);
    }))));
    p.appendChild(finder("Find by name or description", function (text) {
      // what you have first
      var all = found(kinds[kind][1], text);
      var have = all.filter(function (i) { return $gameParty.numItems(i) > 0; }), not = all.filter(function (i) { return $gameParty.numItems(i) <= 0; });
      return have.concat(not).map(function (item) {
        return function () {
          var n = $gameParty.numItems(item), key = kind + ":" + item.id, to = function (want) {
            $gameParty.gainItem(item, Math.max(0, want) - n, false);
            if (state.held[key] !== undefined) state.held[key] = $gameParty.numItems(item);
          };
          return row(plain(item.name), plain(item.description),
            button("\u2212", doing(function () { to(n - 1); }), false, n <= 0),
            input(n, function (v) { var x = whole(v); if (x !== null) to(x); }),
            button("+", doing(function () { to(n + 1); })),
            button("Max", doing(function () { to($gameParty.maxItems(item)); })),
            lockButton(key, function () { return $gameParty.numItems(item); }));
        };
      });
    }));
  }

  function pageVariables(p) {
    p.appendChild(el("div", "note", "Where games keep their own values: affection, days, points and special gauges. Type = and a number to find every variable that has it now, such as =500."));
    p.appendChild(finder("Find by name, number, or =value", function (text) {
      var out = [], names = $dataSystem.variables;
      for (var i = 1; i < names.length; i++) (function (i) {
        var name = plain(names[i]), value = $gameVariables.value(i);
        if (text.charAt(0) === "=" ? String(value).toLowerCase() !== text.slice(1).trim() : text ? name.toLowerCase().indexOf(text) < 0 && String(i) !== text : !name) return;
        out.push(function () {
          var simple = typeof value === "number" || typeof value === "string", locked = state.vars[i] !== undefined;
          if (!simple) return row(name || "No name", "number " + i, el("small", "", "a list: not changed here"));
          return row(name || "No name", "number " + i,
            input(value, function (v) {
              var n = typeof value === "number" ? Number(v) : v;
              if (typeof n === "number" && !isFinite(n)) return;
              if (locked) state.vars[i] = n;
              $gameVariables.setValue(i, n);
            }),
            button(locked ? "Locked" : "Lock", doing(function () { if (locked) delete state.vars[i]; else state.vars[i] = value; }), locked));
        });
      })(i);
      return out;
    }));
  }

  function pageSwitches(p) {
    p.appendChild(el("div", "note", "What has happened in the story, what is open, and the like. Save first: a switch set out of order can stop the story."));
    p.appendChild(finder("Find by name or number", function (text) {
      var out = [], names = $dataSystem.switches;
      for (var i = 1; i < names.length; i++) (function (i) {
        var name = plain(names[i]);
        if (text ? name.toLowerCase().indexOf(text) < 0 && String(i) !== text : !name) return;
        out.push(function () {
          var on = !!$gameSwitches.value(i), b = button("", doing(function () { $gameSwitches.setValue(i, !on); }), on);
          b.className += " sw";
          return row(name || "No name", "number " + i, b);
        });
      })(i);
      return out;
    }));
  }

  var TABS = [["cheats", "Cheats", pageCheats], ["party", "Characters", pageParty], ["items", "Items", pageItems], ["variables", "Variables", pageVariables], ["switches", "Switches", pageSwitches]];

  function build() {
    document.head.appendChild(el("style", "", CSS));
    host = el("div");
    host.id = "hyc";
    // the game listens on the page itself: what is done here stays here
    ["mousedown", "mouseup", "mousemove", "click", "dblclick", "wheel", "mousewheel", "contextmenu", "touchstart", "touchmove", "touchend", "touchcancel", "pointerdown", "pointerup", "pointermove"].forEach(function (name) {
      host.addEventListener(name, function (e) { e.stopPropagation(); });
    });
    host.addEventListener("mousedown", function (e) { if (e.target === host) toggle(); });
    document.body.appendChild(host);
  }

  function draw() {
    if (!open) return;
    var was = body ? body.scrollTop : 0, same = body && body.getAttribute("data-tab") === tab;
    host.textContent = "";
    body = el("div", "in");
    body.setAttribute("data-tab", tab);
    var bar = el("div", "tabs");
    TABS.forEach(function (t) { bar.appendChild(button(t[1], function () { tab = t[0]; said = ""; draw(); }, tab === t[0])); });
    host.appendChild(el("div", "box", undefined, el("div", "top", undefined, el("b", "", "Cheats"), button("Close (Alt+C)", toggle)), bar, body));
    if (!playing()) {
      body.appendChild(el("div", "note", "Start or load a game first, then open this again."));
      return;
    }
    if (said) body.appendChild(card("", el("div", "", said)));
    try {
      TABS.filter(function (t) { return t[0] === tab; })[0][2](body);
    } catch (e) {
      body.appendChild(el("div", "note", "This page does not work in this game: " + (e && e.message ? e.message : e)));
    }
    if (same) body.scrollTop = was;
  }

  function toggle() {
    if (!host) return;
    open = !open;
    said = "";
    host.style.display = open ? "flex" : "none";
    if (!open && document.activeElement && document.activeElement !== document.body) document.activeElement.blur();
    if (window.Input && Input.clear) Input.clear();
    if (window.TouchInput && TouchInput.clear) TouchInput.clear();
    draw();
  }

  function keys(e) {
    var code = e.keyCode || e.which;
    if (e.altKey && !e.ctrlKey && code === 67) {
      if (e.type === "keydown" && !e.repeat) toggle();
      e.preventDefault();
      e.stopImmediatePropagation();
      return;
    }
    if (!open) return;
    if (e.type === "keydown" && code === 27) { toggle(); e.preventDefault(); }
    // typing goes to the panel, never to the game
    e.stopImmediatePropagation();
  }

  function tip() {
    try {
      if (localStorage.getItem(storeKey + ":told")) return;
      localStorage.setItem(storeKey + ":told", "1");
    } catch (e) { /* told each time */ }
    var t = el("div", "", "Press Alt+C for cheats");
    t.id = "hyc-tip";
    document.body.appendChild(t);
    setTimeout(function () { document.body.removeChild(t); }, 6000);
  }

  // after the game's own plugins, so that what they change is kept
  var waiting = setInterval(function () {
    if (!(window.SceneManager && SceneManager._scene && window.Game_Player && window.$dataSystem && window.Scene_Map && document.body)) return;
    clearInterval(waiting);
    load();
    hook();
    build();
    ["keydown", "keyup", "keypress"].forEach(function (name) { window.addEventListener(name, keys, true); });
    tip();
    window.__hyrustCheats.ready = true;
  }, 50);
})();
