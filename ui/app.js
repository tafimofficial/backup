(function () {
  if (!Promise.prototype.finally) {
    Promise.prototype.finally = function (cb) {
      var P = this.constructor;
      return this.then(
        function (v) { return P.resolve(cb()).then(function () { return v; }); },
        function (r) { return P.resolve(cb()).then(function () { throw r; }); }
      );
    };
  }
  var TOKEN = window.__VAULT_TOKEN__ || "";
  var state = {
    tab: "channels",
    dialogs: [],
    chatKindFilter: "all",
    chatSearch: "",
    selectedPeerId: null,
    selectedPeerTitle: "",
    mediaFilter: "media",
    mediaSearch: "",
    mediaSort: "newest",
    mediaView: "timeline",
    mediaItems: [],
    nextOffsetId: 0,
    hasMore: false,
    loadingMedia: false,
    settings: null,
    auth: null,
    lightboxItem: null,
    lightboxList: [],
    lightboxIdx: -1,
    starKeys: {},
    faces: [],
    activeFaceGroup: null,
    driveSub: "cloud",
    driveFolderId: "root",
    driveSearch: "",
    driveData: null,
    vaultUnlocked: false,
    fmPath: "",
    fmSearch: "",
    fmSelected: {},
    fmEntries: [],
    cleanerData: null
  };

  function applyTheme(t) {
    document.body.setAttribute("data-theme", t || "dark");
  }

  function syncDesktopUiClass(forceDesktop) {
    var uaMobile = /Android|iPhone|iPad|iPod|Mobile/i.test(navigator.userAgent || "");
    var useDesktop = !!forceDesktop || (!uaMobile && window.innerWidth >= 840);
    document.body.classList.toggle("desktop-ui", useDesktop);
    if (useDesktop) {
      var subTabFiles = document.querySelector('#drive-subtabs [data-sub="files"]');
      if (subTabFiles) subTabFiles.textContent = "PC Explorer";
      var lbSave = el("lb-save");
      if (lbSave) lbSave.textContent = "Save to PC";
      var offBtn = el("btn-open-local-offline");
      if (offBtn) offBtn.textContent = "Open PC File Explorer & Cleaner (Offline)";
    }
  }
  syncDesktopUiClass(false);
  window.addEventListener("resize", function () { syncDesktopUiClass(state.isDesktop); });

  function apiUpload(url, formData) {
    return fetch(url, {
      method: "POST",
      headers: { "X-Vault-Token": TOKEN },
      body: formData
    }).then(function (res) {
      return res.json().then(function (data) {
        if (!res.ok || data.ok === false) throw new Error(data.error || ("HTTP " + res.status));
        return data;
      });
    });
  }

  function el(id) { return document.getElementById(id); }

  function showToast(msg, type) {
    var t = el("toast");
    t.textContent = msg;
    t.className = "toast " + (type || "");
    clearTimeout(window.__toastTimer);
    window.__toastTimer = setTimeout(function () {
      t.className = "toast hidden";
    }, 3200);
  }

  function api(path, opts) {
    opts = opts || {};
    var headers = opts.headers || {};
    headers["X-Vault-Token"] = TOKEN;
    if (opts.json !== undefined) {
      headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(opts.json);
    }
    opts.headers = headers;
    return fetch(path, opts).then(function (res) {
      return res.json().then(function (data) {
        if (!res.ok || data.ok === false) {
          throw new Error(data.error || ("HTTP " + res.status));
        }
        return data;
      });
    });
  }

  function fmtBytes(b) {
    if (!b || b <= 0) return "0 B";
    var units = ["B", "KB", "MB", "GB"];
    var i = 0;
    var val = b;
    while (val >= 1024 && i < units.length - 1) {
      val /= 1024;
      i++;
    }
    return (i === 0 ? val : val.toFixed(1)) + " " + units[i];
  }

  function fmtDur(s) {
    if (!s || s <= 0) return "";
    var sec = Math.round(s);
    var m = Math.floor(sec / 60);
    var rem = sec % 60;
    return (m < 10 ? "0" : "") + m + ":" + (rem < 10 ? "0" : "") + rem;
  }

  function avatarColor(id) {
    var colors = ["#2563eb", "#0891b2", "#7c3aed", "#db2777", "#059669", "#d97706"];
    return colors[Math.abs(id || 0) % colors.length];
  }

  function initials(title) {
    var parts = (title || "?").trim().split(/\s+/);
    if (parts.length >= 2) return (parts[0][0] + parts[1][0]).toUpperCase();
    return (title || "?").slice(0, 2).toUpperCase();
  }

  function thumbUrl(peerId, msgId) {
    return "/api/media/" + peerId + "/" + msgId + "/thumb?token=" + encodeURIComponent(TOKEN);
  }

  function streamUrl(peerId, msgId, item) {
    var u = "/api/media/" + peerId + "/" + msgId + "/stream?token=" + encodeURIComponent(TOKEN);
    if (item && item.split_msg_ids && item.split_msg_ids.length > 1) {
      u += "&parts=" + encodeURIComponent(item.split_msg_ids.join(","));
    }
    return u;
  }

  // ---- AUTH & INIT ----
  function refreshAuth() {
    return api("/api/settings").then(function (sdata) {
      state.settings = sdata.settings;
      fillSettingsForm(sdata);
      loadStars();
      return api("/api/auth/status");
    }).then(function (adata) {
      state.auth = adata.auth;
      renderAuthOrApp();
    }).catch(function (err) {
      el("auth-screen").classList.remove("hidden");
      showToast(err.message, "err");
    });
  }

  function renderAuthOrApp() {
    var auth = state.auth;
    if (!auth) return;
    if (auth.state === "authorized") {
      el("auth-screen").classList.add("hidden");
      el("app-shell").classList.remove("hidden");
      if (auth.user) {
        var full = (auth.user.first_name + " " + auth.user.last_name).trim() || "Telegram User";
        el("set-user-name").textContent = full;
        el("set-user-meta").textContent = (auth.user.username ? "@" + auth.user.username + " • " : "") + (auth.user.phone || "");
        el("btn-logout").textContent = "Log Out";
        el("btn-logout").className = "btn danger sm";
      }
      loadDialogs(false);
      syncTopbarHeader(state.tab || "channels");
      refreshBackupStatus();
      if (!window.__backupPoller) {
        window.__backupPoller = setInterval(function () {
          if (state.tab === "backup") refreshBackupStatus(true);
        }, 4000);
      }
      return;
    }

    el("app-shell").classList.add("hidden");
    el("auth-screen").classList.remove("hidden");
    el("btn-logout").textContent = "Back to Login";
    el("btn-logout").className = "btn ghost sm";
    el("set-user-name").textContent = "Not Signed In";
    el("set-user-meta").textContent = "Tap Back to Login after saving credentials";

    var cfg = state.settings || {};
    if (cfg.api_id && cfg.api_id > 0) {
      el("login-api-id").value = cfg.api_id;
      el("login-api-hash").value = cfg.api_hash || "";
      el("api-status-badge").textContent = "Ready";
      el("api-status-badge").className = "badge ok";
      el("api-fields").classList.add("hidden");
    } else {
      el("api-status-badge").textContent = "Optional / Set Once";
      el("api-status-badge").className = "badge info";
      el("api-fields").classList.add("hidden");
    }

    el("auth-step-phone").classList.add("hidden");
    el("auth-step-otp").classList.add("hidden");
    el("auth-step-2fa").classList.add("hidden");
    el("step-pill-phone").classList.remove("active");
    el("step-pill-otp").classList.remove("active");
    el("step-pill-2fa").classList.remove("active");

    if (auth.state === "awaiting_code") {
      el("auth-step-otp").classList.remove("hidden");
      el("step-pill-otp").classList.add("active");
      el("otp-phone-label").textContent = auth.phone || "";
    } else if (auth.state === "awaiting_2fa") {
      el("auth-step-2fa").classList.remove("hidden");
      el("step-pill-2fa").classList.add("active");
      el("twofa-hint-label").textContent = auth.hint ? ("Hint: " + auth.hint) : "";
    } else {
      el("auth-step-phone").classList.remove("hidden");
      el("step-pill-phone").classList.add("active");
    }
  }

  el("toggle-api-box").onclick = function () {
    el("api-fields").classList.toggle("hidden");
  };

  el("btn-request-code").onclick = function () {
    var apiId = parseInt(el("login-api-id").value, 10) || 0;
    var apiHash = el("login-api-hash").value.trim();
    var phone = el("login-phone").value.trim();
    var hasSavedApi = state.settings && state.settings.api_id > 0 && state.settings.api_hash;
    if ((!apiId || !apiHash) && !hasSavedApi) {
      el("api-fields").classList.remove("hidden");
      showToast("First-time setup: enter API ID & Hash once below (after that, Phone Number alone works!)", "err");
      return;
    }
    if (!phone) {
      showToast("Enter phone number with country code", "err");
      return;
    }
    el("btn-request-code").disabled = true;
    api("/api/auth/request_code", {
      method: "POST",
      json: {
        phone: phone,
        api_id: apiId > 0 ? apiId : null,
        api_hash: apiHash ? apiHash : null
      }
    }).then(function (data) {
      state.auth = data.auth;
      showToast("OTP requested!", "ok");
      el("btn-request-code").disabled = false;
      renderAuthOrApp();
    }).catch(function (err) {
      el("btn-request-code").disabled = false;
      showToast(err.message, "err");
    });
  };

  el("btn-submit-otp").onclick = function () {
    var code = el("login-otp").value.trim();
    if (!code) return showToast("Enter OTP code", "err");
    el("btn-submit-otp").disabled = true;
    api("/api/auth/submit_code", {
      method: "POST",
      json: { code: code }
    }).then(function (data) {
      state.auth = data.auth;
      el("login-otp").value = "";
      renderAuthOrApp();
      if (data.auth && data.auth.state === "authorized") {
        setTimeout(function () {
          api("/api/settings").then(function (sd) {
            state.settings = sd.settings;
            fillSettingsForm(sd);
            refreshBackupStatus(false);
          }).catch(function () {});
        }, 1200);
      }
    }).catch(function (err) {
      showToast(err.message, "err");
    }).finally(function () {
      el("btn-submit-otp").disabled = false;
    });
  };

  el("btn-submit-2fa").onclick = function () {
    var pw = el("login-2fa").value;
    if (!pw) return showToast("Enter 2FA password", "err");
    el("btn-submit-2fa").disabled = true;
    api("/api/auth/submit_password", {
      method: "POST",
      json: { password: pw }
    }).then(function (data) {
      state.auth = data.auth;
      el("login-2fa").value = "";
      renderAuthOrApp();
      if (data.auth && data.auth.state === "authorized") {
        setTimeout(function () {
          api("/api/settings").then(function (sd) {
            state.settings = sd.settings;
            fillSettingsForm(sd);
            refreshBackupStatus(false);
          }).catch(function () {});
        }, 1200);
      }
    }).catch(function (err) {
      showToast(err.message, "err");
    }).finally(function () {
      el("btn-submit-2fa").disabled = false;
    });
  };

  function cancelPending() {
    api("/api/auth/cancel", { method: "POST" }).then(refreshAuth);
  }
  el("btn-cancel-otp").onclick = cancelPending;
  el("btn-cancel-2fa").onclick = cancelPending;

  el("toggle-2fa-vis").onclick = function () {
    var inp = el("login-2fa");
    inp.type = inp.type === "password" ? "text" : "password";
    el("toggle-2fa-vis").textContent = inp.type === "password" ? "Show" : "Hide";
  };

  el("btn-login-proxy").onclick = function () {
    el("auth-screen").classList.add("hidden");
    el("app-shell").classList.remove("hidden");
    switchTab("settings");
  };

  el("btn-skip-to-backup").onclick = function () {
    el("auth-screen").classList.add("hidden");
    el("app-shell").classList.remove("hidden");
    if (state.settings && state.settings.upload_provider === "mtproto") {
      state.settings.upload_provider = "bot_api";
    }
    switchTab("backup");
    if (state.settings && !state.settings.bot_api_url) {
      runBotDiscover(true);
    }
  };

  el("btn-open-local-offline").onclick = function () {
    el("auth-screen").classList.add("hidden");
    el("app-shell").classList.remove("hidden");
    switchTab("drive");
    switchDriveSub("files");
  };

  el("btn-cycle-theme").onclick = function () {
    var order = ["dark", "light", "silver_glass"];
    var cur = (state.settings && state.settings.theme) || document.body.getAttribute("data-theme") || "dark";
    var next = order[(order.indexOf(cur) + 1) % order.length];
    applyTheme(next);
    if (state.settings) {
      state.settings.theme = next;
      el("set-theme").value = next;
      saveConfigObj(state.settings).catch(function () {});
    }
    showToast("Theme: " + next.replace("_", " "), "ok");
  };

  // ---- TABS ----
  var TAB_TITLES = {
    channels: "Channels & Groups",
    media: "Media Timeline",
    drive: "Cloud Drive & Files",
    backup: "Auto Backup",
    settings: "Settings & APIs"
  };
  var TAB_SUBTITLES = {
    channels: "Select a channel for Auto-Backup, Drive linking, or Media browsing",
    media: "Photos, Videos, Audio, Documents & On-Device Face Grouping",
    drive: "Cloud Folders, AES-256 Private Vault & Local Explorer",
    backup: "24/7 Engine, Folder Selection & Cross-Device Cloud JSON Receipts",
    settings: "Credentials, Dual-Bot Router, LocalSend LAN & 2 GB Cache"
  };
  function syncTopbarHeader(t) {
    el("topbar-title").textContent = TAB_TITLES[t] || "TeleVault";
    if (el("topbar-subtitle")) el("topbar-subtitle").textContent = TAB_SUBTITLES[t] || "";
  }

  function switchTab(tab) {
    state.tab = tab;
    var tabs = ["channels", "media", "drive", "backup", "settings"];
    syncTopbarHeader(tab);
    tabs.forEach(function (t) {
      el("tab-" + t).classList.toggle("hidden", t !== tab);
    });
    var navBtns = document.querySelectorAll(".nav-btn");
    for (var i = 0; i < navBtns.length; i++) {
      navBtns[i].classList.toggle("active", navBtns[i].getAttribute("data-tab") === tab);
    }
    if (tab === "drive") switchDriveSub(state.driveSub || "cloud");
    if (tab === "backup") refreshBackupStatus();
    if (tab === "settings") {
      api("/api/settings").then(function (d) {
        state.settings = d.settings;
        fillSettingsForm(d);
      });
    }
  }

  var navBtns = document.querySelectorAll(".nav-btn");
  for (var i = 0; i < navBtns.length; i++) {
    navBtns[i].onclick = function () {
      switchTab(this.getAttribute("data-tab"));
    };
  }

  el("btn-topbar-refresh").onclick = function () {
    if (state.tab === "channels") loadDialogs(true);
    else if (state.tab === "media") {
      if (state.mediaFilter === "people") loadFaces();
      else if (state.mediaFilter === "starred") loadStarredGallery();
      else if (state.selectedPeerId) openChannelMedia(state.selectedPeerId, state.selectedPeerTitle);
    }
    else if (state.tab === "drive") switchDriveSub(state.driveSub || "cloud");
    else if (state.tab === "backup") refreshBackupStatus();
    else refreshAuth();
  };

  // ---- CHANNELS & GROUPS ----
  function loadDialogs(force) {
    var container = el("dialogs-list");
    if (force || state.dialogs.length === 0) {
      container.innerHTML = '<div class="empty-box"><p class="muted">Loading channels &amp; groups...</p></div>';
    }
    api("/api/dialogs?refresh=" + (force ? "true" : "false")).then(function (data) {
      state.dialogs = data.dialogs || [];
      renderDialogs();
    }).catch(function (err) {
      container.innerHTML = '<div class="empty-box"><p>' + err.message + '</p></div>';
    });
  }

  function inspectDialog(d) {
    if (!d) return;
    state.inspectedDialogId = d.id;
    var emptyEl = el("inspector-empty");
    var bodyEl = el("inspector-body");
    if (!emptyEl || !bodyEl) return;
    emptyEl.classList.add("hidden");
    bodyEl.classList.remove("hidden");
    var isTarget = state.settings && state.settings.backup_chat_id === d.id;

    var av = el("insp-avatar");
    av.style.background = avatarColor(d.id);
    av.textContent = initials(d.title);
    el("insp-title").textContent = d.title || "Channel";

    var subHtml = '<span class="badge ' + (d.kind === "channel" ? "info" : (d.kind === "saved" ? "ok" : "")) + '">' + d.kind + '</span>';
    if (d.username) subHtml += '<span>@' + escapeHtml(d.username) + '</span>';
    if (isTarget) subHtml += '<span class="badge ok">Backup Target</span>';
    el("insp-sub").innerHTML = subHtml;
    el("insp-peer-id").textContent = String(d.id);

    el("btn-insp-copy-id").onclick = function () {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(String(d.id)).then(function () {
          showToast("Copied ID: " + d.id, "ok");
        });
      } else {
        showToast("Peer ID: " + d.id, "");
      }
    };
    el("btn-insp-use-backup").textContent = isTarget ? "Current Backup Target ✓" : "Set as Auto-Backup Target";
    el("btn-insp-use-backup").className = isTarget ? "btn primary full" : "btn primary full";
    el("btn-insp-use-backup").onclick = function () { setBackupChannel(d); };
    el("btn-insp-open-media").onclick = function () { openChannelMedia(d.id, d.title); };
    el("btn-insp-link-drive").onclick = function () {
      api("/api/drive/folder/link", {
        method: "POST",
        json: { peer_id: d.id, name: d.title, color: avatarColor(d.id) }
      }).then(function () {
        showToast("Linked to Cloud Drive!", "ok");
      }).catch(function (err) { showToast(err.message, "err"); });
    };
  }

  function renderDialogs() {
    var q = (state.chatSearch || "").toLowerCase();
    var kind = state.chatKindFilter;
    var list = state.dialogs.filter(function (d) {
      if (kind !== "all" && d.kind !== kind) return false;
      if (q && d.title.toLowerCase().indexOf(q) === -1 && d.username.toLowerCase().indexOf(q) === -1) return false;
      return true;
    });

    var container = el("dialogs-list");
    container.innerHTML = "";
    if (list.length === 0) {
      container.innerHTML = '<div class="empty-box"><p class="muted">No matching chats found.</p></div>';
      return;
    }

    var activeInsp = null;
    list.forEach(function (d) {
      if (state.inspectedDialogId === d.id) activeInsp = d;
    });
    if (!activeInsp) {
      var targetId = state.settings && state.settings.backup_chat_id;
      activeInsp = list.filter(function (d) { return d.id === targetId; })[0] || list[0];
    }
    inspectDialog(activeInsp);

    list.forEach(function (d) {
      var card = document.createElement("div");
      var isTarget = state.settings && state.settings.backup_chat_id === d.id;
      var isSelected = activeInsp && activeInsp.id === d.id;
      card.className = "chat-card" + (isSelected ? " selected" : "");

      var head = document.createElement("div");
      head.className = "chat-card-head";

      var av = document.createElement("div");
      av.className = "avatar";
      av.style.background = avatarColor(d.id);
      av.textContent = initials(d.title);

      var info = document.createElement("div");
      info.className = "chat-info";
      info.innerHTML = '<div class="chat-title"></div><div class="chat-sub"></div>';
      info.querySelector(".chat-title").textContent = d.title;
      var subHtml = '<span class="badge ' + (d.kind === "channel" ? "info" : (d.kind === "saved" ? "ok" : "")) + '">' + d.kind + '</span>';
      if (d.username) subHtml += '<span>@' + escapeHtml(d.username) + '</span>';
      if (isTarget) subHtml += '<span class="badge ok">Backup Target</span>';
      info.querySelector(".chat-sub").innerHTML = subHtml;

      head.appendChild(av);
      head.appendChild(info);

      var actWrap = document.createElement("div");
      actWrap.className = "chat-card-actions";
      if (d.kind === "channel" || d.kind === "group" || d.kind === "saved") {
        var bkBtn = document.createElement("button");
        bkBtn.className = isTarget ? "btn sm primary" : "btn sm ghost";
        bkBtn.textContent = isTarget ? "Target ✓" : "Use Backup";
        bkBtn.onclick = function (e) {
          e.stopPropagation();
          setBackupChannel(d);
        };
        actWrap.appendChild(bkBtn);
      }
      var linkBtn = document.createElement("button");
      linkBtn.className = "btn sm ghost";
      linkBtn.textContent = "+ Drive";
      linkBtn.onclick = function (e) {
        e.stopPropagation();
        api("/api/drive/folder/link", {
          method: "POST",
          json: { peer_id: d.id, name: d.title, color: avatarColor(d.id) }
        }).then(function () {
          showToast("Linked to Cloud Drive!", "ok");
        }).catch(function (err) { showToast(err.message, "err"); });
      };

      var act = document.createElement("button");
      act.className = "btn sm ghost";
      act.textContent = "Media";
      act.onclick = function (e) {
        e.stopPropagation();
        openChannelMedia(d.id, d.title);
      };
      card.onclick = function () {
        if (document.body.classList.contains("desktop-ui")) {
          state.inspectedDialogId = d.id;
          var cards = container.querySelectorAll(".chat-card");
          for (var c = 0; c < cards.length; c++) cards[c].classList.remove("selected");
          card.classList.add("selected");
          inspectDialog(d);
        } else {
          openChannelMedia(d.id, d.title);
        }
      };

      actWrap.appendChild(linkBtn);
      actWrap.appendChild(act);
      card.appendChild(head);
      card.appendChild(actWrap);
      container.appendChild(card);
    });
  }

  el("chat-search").oninput = function () {
    state.chatSearch = this.value;
    renderDialogs();
  };

  var chatChips = document.querySelectorAll("#chat-type-chips .chip");
  for (var i = 0; i < chatChips.length; i++) {
    chatChips[i].onclick = function () {
      for (var j = 0; j < chatChips.length; j++) chatChips[j].classList.remove("active");
      this.classList.add("active");
      state.chatKindFilter = this.getAttribute("data-kind");
      renderDialogs();
    };
  }

  // ---- MEDIA GALLERY ----
  function openChannelMedia(peerId, title) {
    state.selectedPeerId = peerId;
    state.selectedPeerTitle = title;
    state.mediaItems = [];
    state.nextOffsetId = 0;
    state.hasMore = false;
    el("media-channel-name").textContent = title || ("Chat " + peerId);
    el("media-empty").classList.add("hidden");
    switchTab("media");
    fetchMediaPage(true);
  }

  var thumbObserver = ("IntersectionObserver" in window)
    ? new IntersectionObserver(function (entries) {
        entries.forEach(function (entry) {
          if (entry.isIntersecting) {
            var img = entry.target;
            var src = img.getAttribute("data-src");
            if (src) {
              img.src = src;
              img.removeAttribute("data-src");
            }
            thumbObserver.unobserve(img);
          }
        });
      }, { rootMargin: "220px" })
    : null;

  function fetchMediaPage(reset) {
    if (!state.selectedPeerId || state.loadingMedia) return;
    state.loadingMedia = true;
    var offset = reset ? 0 : (state.nextOffsetId || 0);
    if (reset) {
      el("media-grid").innerHTML = "";
      el("files-list").innerHTML = "";
      el("media-load-more-wrap").classList.add("hidden");
    } else {
      el("btn-load-more").textContent = "Loading...";
      el("btn-load-more").disabled = true;
    }

    api("/api/media/" + state.selectedPeerId + "?filter=" + encodeURIComponent(state.mediaFilter) + "&offset_id=" + offset + "&limit=30")
      .then(function (data) {
        var page = data.page;
        state.nextOffsetId = page.next_offset_id || 0;
        state.hasMore = !!page.has_more;
        var items = page.items || [];
        state.mediaItems = reset ? items : state.mediaItems.concat(items);
        renderMediaGallery();
        el("media-load-more-wrap").classList.toggle("hidden", !state.hasMore);
        state.loadingMedia = false;
        el("btn-load-more").textContent = "Load Older Media";
        el("btn-load-more").disabled = false;
      })
      .catch(function (err) {
        showToast(err.message, "err");
        state.loadingMedia = false;
        el("btn-load-more").textContent = "Load Older Media";
        el("btn-load-more").disabled = false;
      });
  }

  function loadStars() {
    api("/api/stars").then(function (d) {
      var map = {};
      (d.keys || []).forEach(function (k) { map[k] = true; });
      state.starKeys = map;
    }).catch(function () {});
  }

  function starKeyForTg(item) {
    return "tg:" + item.peer_id + ":" + item.msg_id;
  }

  function toggleStarTgItem(item, btnEl) {
    var key = starKeyForTg(item);
    api("/api/stars/toggle", {
      method: "POST",
      json: {
        key: key,
        source: "tg",
        peer_id: item.peer_id,
        msg_id: item.msg_id,
        drive_id: "",
        name: item.file_name,
        kind: item.kind,
        size: item.size || 0,
        date: item.date || 0
      }
    }).then(function (d) {
      if (d.starred) state.starKeys[key] = true;
      else delete state.starKeys[key];
      if (btnEl) {
        btnEl.textContent = d.starred ? "★" : "☆";
        btnEl.classList.toggle("starred", !!d.starred);
      }
      if (state.mediaFilter === "starred") loadStarredGallery();
    }).catch(function (e) { showToast(e.message, "err"); });
  }

  function loadStarredGallery() {
    api("/api/stars").then(function (d) {
      var list = (d.stars || []).filter(function (s) { return s.source === "tg"; }).map(function (s) {
        return {
          peer_id: s.peer_id,
          msg_id: s.msg_id,
          kind: s.kind,
          file_name: s.name,
          mime_type: "",
          size: s.size,
          date: s.date,
          caption: "",
          from_document: false
        };
      });
      state.mediaItems = list;
      state.hasMore = false;
      el("media-load-more-wrap").classList.add("hidden");
      renderMediaGallery();
    });
  }

  function fmtMonthYear(sec) {
    if (!sec) return "Undated";
    var d = new Date(sec * 1000);
    var months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    return months[d.getMonth()] + " " + d.getFullYear();
  }

  function renderMediaGallery() {
    var grid = el("media-grid");
    var filesList = el("files-list");
    var facesPanel = el("faces-panel");

    if (state.mediaFilter === "people") {
      grid.classList.add("hidden");
      filesList.classList.add("hidden");
      el("media-empty").classList.add("hidden");
      el("media-load-more-wrap").classList.add("hidden");
      facesPanel.classList.remove("hidden");
      return;
    }
    facesPanel.classList.add("hidden");

    var q = (state.mediaSearch || "").trim().toLowerCase();
    var filtered = (state.mediaItems || []).filter(function (it) {
      if (!q) return true;
      return (it.file_name || "").toLowerCase().indexOf(q) !== -1 ||
        (it.caption || "").toLowerCase().indexOf(q) !== -1;
    }).slice();

    if (state.mediaSort === "oldest") {
      filtered.sort(function (a, b) { return (a.date || 0) - (b.date || 0); });
    } else if (state.mediaSort === "largest") {
      filtered.sort(function (a, b) { return (b.size || 0) - (a.size || 0); });
    } else if (state.mediaSort === "name") {
      filtered.sort(function (a, b) { return String(a.file_name || "").localeCompare(String(b.file_name || "")); });
    } else {
      filtered.sort(function (a, b) { return (b.date || 0) - (a.date || 0); });
    }

    var isListMode = state.mediaFilter === "files" || state.mediaFilter === "audio" || state.mediaView === "list";
    grid.classList.toggle("hidden", isListMode);
    filesList.classList.toggle("hidden", !isListMode);
    grid.innerHTML = "";
    filesList.innerHTML = "";

    if (filtered.length === 0) {
      el("media-empty").classList.remove("hidden");
      el("media-empty").querySelector("p").textContent = state.selectedPeerId || state.mediaFilter === "starred"
        ? "No matching items found."
        : "Select a channel or group from the Channels tab to view media.";
      return;
    }
    el("media-empty").classList.add("hidden");

    var lastHeader = "";
    filtered.forEach(function (item) {
      var monthLabel = fmtMonthYear(item.date);
      if (state.mediaView === "timeline" && monthLabel !== lastHeader) {
        lastHeader = monthLabel;
        var hdr = document.createElement("div");
        hdr.className = "timeline-header";
        hdr.style.gridColumn = "1 / -1";
        hdr.textContent = monthLabel;
        if (isListMode) filesList.appendChild(hdr);
        else grid.appendChild(hdr);
      }

      var starred = !!state.starKeys[starKeyForTg(item)];
      if (isListMode) {
        var row = document.createElement("div");
        row.className = "file-row";
        var ext = (item.file_name.split(".").pop() || item.kind || "FILE").slice(0, 4).toUpperCase();
        row.innerHTML =
          '<div class="file-ext">' + escapeHtml(ext) + '</div>' +
          '<div class="chat-info" style="cursor:pointer;"><div class="chat-title">' + escapeHtml(item.file_name) + '</div>' +
          '<div class="chat-sub">' + fmtBytes(item.size) + ' • ' + fmtMonthYear(item.date) + '</div></div>' +
          '<button class="btn sm ghost btn-row-star">' + (starred ? "★" : "☆") + '</button>' +
          '<button class="btn sm ghost btn-file-save">Save</button>' +
          '<button class="btn sm primary btn-file-ls">Send</button>';
        row.querySelector(".chat-info").onclick = function () { openLightbox(item); };
        var sbtn = row.querySelector(".btn-row-star");
        sbtn.onclick = function () { toggleStarTgItem(item, sbtn); };
        row.querySelector(".btn-file-save").onclick = function () { saveMediaItem(item); };
        row.querySelector(".btn-file-ls").onclick = function () { sendLocalItem(item); };
        filesList.appendChild(row);
        return;
      }

      var tile = document.createElement("div");
      tile.className = "media-tile";

      var img = document.createElement("img");
      img.alt = item.file_name;
      img.decoding = "async";
      var tUrl = thumbUrl(item.peer_id, item.msg_id);
      if (thumbObserver) {
        img.setAttribute("data-src", tUrl);
        thumbObserver.observe(img);
      } else {
        img.src = tUrl;
      }
      tile.appendChild(img);

      if (item.from_document) {
        var db = document.createElement("span");
        db.className = "tile-doc-badge";
        if (item.split_msg_ids && item.split_msg_ids.length > 1) {
          db.textContent = "SPLIT (" + item.split_msg_ids.length + ")";
        } else {
          db.textContent = item.kind === "video" ? "DOC VID" : "DOC IMG";
        }
        tile.appendChild(db);
      }

      var starBtn = document.createElement("button");
      starBtn.className = "tile-star-btn" + (starred ? " starred" : "");
      starBtn.textContent = starred ? "★" : "☆";
      starBtn.onclick = function (e) {
        e.stopPropagation();
        toggleStarTgItem(item, starBtn);
      };
      tile.appendChild(starBtn);

      if (item.kind === "video") {
        var vb = document.createElement("span");
        vb.className = "tile-vid-badge";
        vb.textContent = "▶ " + (fmtDur(item.duration_secs) || "VID");
        tile.appendChild(vb);
      }

      tile.onclick = function () { openLightbox(item); };
      grid.appendChild(tile);
    });
  }

  el("media-search").oninput = function () {
    state.mediaSearch = this.value;
    renderMediaGallery();
  };
  el("media-sort").onchange = function () {
    state.mediaSort = this.value;
    renderMediaGallery();
  };
  el("media-view-mode").onchange = function () {
    state.mediaView = this.value;
    renderMediaGallery();
  };

  var mediaChips = document.querySelectorAll("#media-filter-chips .chip");
  for (var i = 0; i < mediaChips.length; i++) {
    mediaChips[i].onclick = function () {
      for (var j = 0; j < mediaChips.length; j++) mediaChips[j].classList.remove("active");
      this.classList.add("active");
      state.mediaFilter = this.getAttribute("data-filter");
      if (state.mediaFilter === "people") {
        renderMediaGallery();
        loadFaces();
      } else if (state.mediaFilter === "starred") {
        loadStarredGallery();
      } else if (state.selectedPeerId) {
        fetchMediaPage(true);
      } else {
        renderMediaGallery();
      }
    };
  }

  function loadFaces() {
    api("/api/faces").then(function (d) {
      state.faces = d.groups || [];
      renderFaces();
    }).catch(function () {});
  }

  function scanFaces(reset) {
    el("btn-scan-faces").disabled = true;
    el("btn-scan-faces").textContent = "Scanning...";
    api("/api/faces/scan", { method: "POST", json: { reset: !!reset } }).then(function (d) {
      el("btn-scan-faces").disabled = false;
      el("btn-scan-faces").textContent = "Scan";
      state.faces = d.groups || [];
      showToast("Detected " + (d.new_faces || 0) + " face(s) offline", "ok");
      renderFaces();
    }).catch(function (e) {
      el("btn-scan-faces").disabled = false;
      el("btn-scan-faces").textContent = "Scan";
      showToast(e.message, "err");
    });
  }

  function renderFaces() {
    var strip = el("faces-strip");
    strip.innerHTML = "";
    if (!state.faces || state.faces.length === 0) {
      strip.innerHTML = '<p class="muted small">Tap Scan to group faces locally on your phone (0 data leaves your device).</p>';
      el("faces-active-bar").classList.add("hidden");
      el("faces-photos-grid").innerHTML = "";
      return;
    }
    state.faces.forEach(function (g) {
      var card = document.createElement("div");
      card.className = "face-card";
      card.innerHTML = '<img src="/api/files/preview?path=' + encodeURIComponent(g.cover_path) + '&token=' + encodeURIComponent(TOKEN) + '">' +
        '<div class="face-name">' + escapeHtml(g.name) + ' (' + g.photo_paths.length + ')</div>';
      card.onclick = function () {
        state.activeFaceGroup = g;
        renderActiveFacePhotos();
      };
      strip.appendChild(card);
    });
    if (!state.activeFaceGroup && state.faces.length > 0) {
      state.activeFaceGroup = state.faces[0];
    }
    renderActiveFacePhotos();
  }

  function renderActiveFacePhotos() {
    var g = state.activeFaceGroup;
    var bar = el("faces-active-bar");
    var grid = el("faces-photos-grid");
    grid.innerHTML = "";
    if (!g) { bar.classList.add("hidden"); return; }
    bar.classList.remove("hidden");
    el("faces-active-name").textContent = g.name + " • " + g.photo_paths.length + " photos";
    g.photo_paths.forEach(function (p) {
      var tile = document.createElement("div");
      tile.className = "media-tile";
      var img = document.createElement("img");
      img.src = "/api/files/preview?path=" + encodeURIComponent(p) + "&token=" + encodeURIComponent(TOKEN);
      tile.appendChild(img);
      tile.onclick = function () {
        openLocalImageLightbox(p);
      };
      grid.appendChild(tile);
    });
  }

  function openLocalImageLightbox(path) {
    releaseLightboxStage();
    state.lightboxItem = null;
    state.lightboxList = [];
    el("lb-title").textContent = path.split("/").pop();
    el("lb-subtitle").textContent = path;
    el("lb-counter").textContent = "Local";
    el("lb-prev").disabled = true;
    el("lb-next").disabled = true;
    var img = document.createElement("img");
    img.src = "/api/files/preview?path=" + encodeURIComponent(path) + "&token=" + encodeURIComponent(TOKEN);
    el("lb-stage").appendChild(img);
    el("lb-caption").classList.add("hidden");
    el("lightbox").classList.remove("hidden");
  }

  el("btn-scan-faces").onclick = function () { scanFaces(false); };
  el("btn-rescan-faces").onclick = function () { scanFaces(true); };
  el("btn-rename-face").onclick = function () {
    if (!state.activeFaceGroup) return;
    var nn = prompt("Person name:", state.activeFaceGroup.name);
    if (!nn) return;
    api("/api/faces/rename", { method: "POST", json: { id: state.activeFaceGroup.id, name: nn } }).then(function (d) {
      state.faces = d.groups || [];
      state.activeFaceGroup = state.faces.find(function (x) { return x.id === state.activeFaceGroup.id; }) || null;
      renderFaces();
    });
  };
  el("btn-upload-face-photos").onclick = function () {
    if (!state.activeFaceGroup) return;
    var g = state.activeFaceGroup;
    showToast("Uploading " + g.photo_paths.length + " photos to Cloud Drive...", "");
    var chain = Promise.resolve();
    g.photo_paths.forEach(function (p) {
      chain = chain.then(function () {
        return api("/api/drive/upload_local", { method: "POST", json: { path: p, folder_id: state.driveFolderId || "root", vault: false } });
      });
    });
    chain.then(function () { showToast("Uploaded " + g.name + "'s photos to Cloud!", "ok"); })
      .catch(function (e) { showToast(e.message, "err"); });
  };

  el("btn-load-more").onclick = function () { fetchMediaPage(false); };
  el("btn-go-channels").onclick = function () { switchTab("channels"); };
  function openMediaChannelSwitch() {
    openChannelPicker(function (d) {
      openChannelMedia(d.id, d.title);
    });
  }
  el("btn-switch-channel").onclick = openMediaChannelSwitch;
  el("media-channel-banner-tap").onclick = openMediaChannelSwitch;

  // ---- LIGHTBOX (WITH LEFT/RIGHT SWIPE, AUDIO PLAYER & VAULT STREAM) ----
  function releaseLightboxStage() {
    var stage = el("lb-stage");
    var mediaEls = stage.querySelectorAll("video, audio");
    for (var i = 0; i < mediaEls.length; i++) {
      try {
        mediaEls[i].pause();
        mediaEls[i].removeAttribute("src");
        mediaEls[i].load();
      } catch (e) {}
    }
    stage.innerHTML = "";
    stage.style.transition = "";
    stage.style.transform = "";
  }

  function openLightbox(item) {
    var list = state.mediaItems.filter(function (x) {
      return x.kind === "image" || x.kind === "video" || x.kind === "audio";
    });
    var idx = -1;
    for (var i = 0; i < list.length; i++) {
      if (list[i].peer_id === item.peer_id && list[i].msg_id === item.msg_id) {
        idx = i;
        break;
      }
    }
    if (idx < 0) {
      list = [item];
      idx = 0;
    }
    state.lightboxList = list;
    openLightboxAt(idx);
  }

  function openLightboxAt(idx) {
    var list = state.lightboxList || [];
    if (idx < 0 || idx >= list.length) return;
    state.lightboxIdx = idx;
    var item = list[idx];
    state.lightboxItem = item;

    releaseLightboxStage();
    el("lb-title").textContent = item.file_name;
    var splitNote = (item.split_msg_ids && item.split_msg_ids.length > 1)
      ? (" • Split (" + item.split_msg_ids.length + " parts) • Live Stream")
      : (item.from_document ? " • Document as " + item.kind : "");
    el("lb-subtitle").textContent = fmtBytes(item.size) + splitNote;
    el("lb-counter").textContent = (idx + 1) + " / " + list.length;
    el("lb-prev").disabled = idx <= 0;
    el("lb-next").disabled = (idx >= list.length - 1) && !state.hasMore;

    var starEl = el("lb-star");
    if (starEl) {
      var st = !!state.starKeys[starKeyForTg(item)];
      starEl.textContent = st ? "★" : "☆";
    }

    var stage = el("lb-stage");
    var url = item.__directUrl || streamUrl(item.peer_id, item.msg_id, item);
    if (item.kind === "video") {
      var vid = document.createElement("video");
      vid.controls = true;
      vid.autoplay = true;
      vid.preload = "metadata";
      vid.setAttribute("playsinline", "true");
      vid.src = url;
      stage.appendChild(vid);
    } else if (item.kind === "audio") {
      var box = document.createElement("div");
      box.style.textAlign = "center";
      box.style.width = "92%";
      box.innerHTML = '<div style="font-size:48px;margin-bottom:14px;">🎵</div><div style="margin-bottom:14px;font-weight:700;">' + escapeHtml(item.file_name) + '</div>';
      var aud = document.createElement("audio");
      aud.controls = true;
      aud.autoplay = true;
      aud.style.width = "100%";
      aud.src = url;
      box.appendChild(aud);
      stage.appendChild(box);
    } else {
      var img = document.createElement("img");
      img.src = url;
      img.alt = item.file_name;
      stage.appendChild(img);
    }
    if (item.caption) {
      el("lb-caption").textContent = item.caption;
      el("lb-caption").classList.remove("hidden");
    } else {
      el("lb-caption").classList.add("hidden");
    }
    el("lightbox").classList.remove("hidden");
  }

  function stepLightbox(delta) {
    var next = state.lightboxIdx + delta;
    if (next < 0) return;
    if (next < state.lightboxList.length) {
      openLightboxAt(next);
      return;
    }
    if (delta > 0 && state.hasMore && !state.loadingMedia) {
      showToast("Loading older media...", "");
      fetchMediaPage(false);
      var checkTimer = setInterval(function () {
        if (!state.loadingMedia) {
          clearInterval(checkTimer);
          state.lightboxList = state.mediaItems.filter(function (x) {
            return x.kind === "image" || x.kind === "video";
          });
          if (state.lightboxIdx + 1 < state.lightboxList.length) {
            openLightboxAt(state.lightboxIdx + 1);
          } else {
            showToast("Reached end of media", "");
          }
        }
      }, 150);
    }
  }

  el("lb-prev").onclick = function (e) {
    e.stopPropagation();
    stepLightbox(-1);
  };
  el("lb-next").onclick = function (e) {
    e.stopPropagation();
    stepLightbox(1);
  };

  (function setupLightboxSwipe() {
    var stage = el("lb-stage");
    var startX = 0;
    var startY = 0;
    var startT = 0;
    var curDx = 0;
    var tracking = false;
    var horizontal = false;

    stage.addEventListener("touchstart", function (e) {
      if (!e.touches || e.touches.length !== 1) {
        tracking = false;
        return;
      }
      var target = e.target;
      if (target && target.tagName === "VIDEO") {
        var rect = target.getBoundingClientRect();
        // Leave bottom 58px of video player free for Android native seekbar scrubbing
        if (e.touches[0].clientY > rect.bottom - 58) {
          tracking = false;
          return;
        }
      }
      startX = e.touches[0].clientX;
      startY = e.touches[0].clientY;
      startT = Date.now();
      curDx = 0;
      tracking = true;
      horizontal = false;
      stage.style.transition = "none";
    }, { passive: true });

    stage.addEventListener("touchmove", function (e) {
      if (!tracking || !e.touches || e.touches.length !== 1) return;
      var dx = e.touches[0].clientX - startX;
      var dy = e.touches[0].clientY - startY;
      if (!horizontal) {
        if (Math.abs(dx) > 12 && Math.abs(dx) > Math.abs(dy) * 1.15) {
          horizontal = true;
        } else if (Math.abs(dy) > 14) {
          tracking = false;
          return;
        }
      }
      if (horizontal) {
        curDx = dx;
        stage.style.transform = "translate3d(" + dx + "px, 0, 0)";
        if (e.cancelable) e.preventDefault();
      }
    }, { passive: false });

    function endSwipe() {
      if (!tracking) return;
      tracking = false;
      if (!horizontal) {
        stage.style.transform = "";
        return;
      }
      var dt = Date.now() - startT;
      var goNext = curDx < -55 || (curDx < -24 && dt < 260);
      var goPrev = curDx > 55 || (curDx > 24 && dt < 260);
      if (goNext && (state.lightboxIdx < state.lightboxList.length - 1 || state.hasMore)) {
        stage.style.transition = "transform 0.14s ease-out";
        stage.style.transform = "translate3d(-100%, 0, 0)";
        setTimeout(function () { stepLightbox(1); }, 130);
      } else if (goPrev && state.lightboxIdx > 0) {
        stage.style.transition = "transform 0.14s ease-out";
        stage.style.transform = "translate3d(100%, 0, 0)";
        setTimeout(function () { stepLightbox(-1); }, 130);
      } else {
        stage.style.transition = "transform 0.18s ease-out";
        stage.style.transform = "translate3d(0, 0, 0)";
      }
    }

    stage.addEventListener("touchend", endSwipe, { passive: true });
    stage.addEventListener("touchcancel", endSwipe, { passive: true });
  })();

  document.addEventListener("keydown", function (e) {
    if (el("lightbox").classList.contains("hidden")) return;
    if (e.key === "ArrowLeft") stepLightbox(-1);
    else if (e.key === "ArrowRight") stepLightbox(1);
    else if (e.key === "Escape") el("lb-close").click();
  });

  el("lb-close").onclick = function () {
    releaseLightboxStage();
    el("lightbox").classList.add("hidden");
    state.lightboxItem = null;
    state.lightboxIdx = -1;
  };

  el("lb-star").onclick = function () {
    if (state.lightboxItem && !state.lightboxItem.__driveId) {
      toggleStarTgItem(state.lightboxItem, el("lb-star"));
    }
  };

  el("lb-save").onclick = function () {
    if (!state.lightboxItem) return;
    if (state.lightboxItem.__driveId) saveDriveFile(state.lightboxItem.__driveId);
    else saveMediaItem(state.lightboxItem);
  };

  el("lb-localsend").onclick = function () {
    if (state.lightboxItem && !state.lightboxItem.__driveId) sendLocalItem(state.lightboxItem);
  };

  function saveMediaItem(item) {
    showToast("Downloading & saving to " + (state.isDesktop ? "PC" : "phone") + "...", "");
    var saveUrl = "/api/media/" + item.peer_id + "/" + item.msg_id + "/save";
    if (item.split_msg_ids && item.split_msg_ids.length > 1) {
      saveUrl += "?parts=" + encodeURIComponent(item.split_msg_ids.join(","));
    }
    api(saveUrl, { method: "POST" })
      .then(function (d) { showToast("Saved: " + d.saved, "ok"); })
      .catch(function (err) { showToast(err.message, "err"); });
  }

  function sendLocalItem(item) {
    var cfg = state.settings || {};
    if (!cfg.localsend_target_host) {
      showToast("Scanning Wi-Fi for LocalSend receiver...", "");
      api("/api/localsend/discover", { method: "POST" }).then(function (d) {
        var devs = (d.devices || []).filter(function (dev) { return dev.kind !== "bot_api"; });
        if (devs.length === 0) {
          showToast("No LocalSend found. Set IP in Settings.", "err");
          return;
        }
        openModal("Send via LocalSend", devs.map(function (dev) {
          return {
            title: dev.alias + " (" + dev.ip + ")",
            sub: dev.device_model,
            onClick: function () {
              executeLocalSend(item, { host: dev.ip, port: dev.port, scheme: dev.scheme });
            }
          };
        }));
      }).catch(function (e) { showToast(e.message, "err"); });
      return;
    }
    executeLocalSend(item, {});
  }

  function executeLocalSend(item, ov) {
    showToast("Sending " + item.file_name + " via LocalSend...", "");
    api("/api/media/" + item.peer_id + "/" + item.msg_id + "/localsend", {
      method: "POST",
      json: ov
    }).then(function (d) {
      showToast(d.message || "Sent!", "ok");
    }).catch(function (err) {
      showToast(err.message, "err");
    });
  }

  // ---- AUTO BACKUP ----
  function refreshBackupStatus(pollOnly) {
    api("/api/device/status").then(function (dd) {
      var dev = dd.device || {};
      state.isDesktop = !!dev.is_desktop;
      syncDesktopUiClass(state.isDesktop);
      el("perm-warning").classList.toggle("hidden", !!dev.has_media);
      var batBtn = el("btn-set-battery");
      if (batBtn) batBtn.classList.toggle("hidden", !!dev.is_desktop);
    }).catch(function () {});

    api("/api/backup/status").then(function (data) {
      var b = data.backup;
      el("bk-enabled").checked = !!b.enabled;
      el("bk-target-name").textContent = b.target_chat_title || "Tap Choose to select channel";
      el("bk-stat-count").textContent = b.total_uploaded_count || 0;
      el("bk-stat-pending").textContent = b.pending_count || 0;
      el("bk-stat-bytes").textContent = fmtBytes(b.total_uploaded_bytes || 0);
      el("bk-stat-failed").textContent = b.failed_count || 0;
      if (el("bk-stat-cloud-json")) {
        el("bk-stat-cloud-json").textContent = (b.remote_receipts_count || 0) + " • " + (b.failed_count || 0);
      }
      if (el("topbar-cloud-pill")) {
        var rCnt = b.remote_receipts_count || 0;
        el("topbar-cloud-pill").textContent = rCnt + " Cloud JSON" + (rCnt === 1 ? "" : "s");
        el("topbar-cloud-pill").classList.toggle("hidden", !(rCnt > 0 || b.remote_syncing));
      }
      if (el("sb-sync-pill")) {
        el("sb-sync-pill").textContent = b.remote_syncing ? "Cloud Sync" : (b.running ? "Uploading" : (b.enabled ? "Active" : "Paused"));
        el("sb-sync-pill").className = "badge " + (b.running || b.remote_syncing ? "info" : (b.enabled ? "ok" : ""));
        el("sb-target-label").textContent = b.target_chat_title || "No backup channel";
        el("sb-counts-label").textContent = (b.total_uploaded_count || 0) + " up • " + (b.pending_count || 0) + " left";
      }
      el("btn-backup-retry").classList.toggle("hidden", !(b.failed_count > 0));
      el("backup-state-pill").textContent = b.state_label || "Idle";
      el("backup-state-pill").className = "badge " + (b.running ? "info" : (b.last_error ? "err" : (b.enabled ? "ok" : "")));
      el("topbar-sync-badge").classList.toggle("hidden", !b.running);
      var statusMsg = b.last_error || ((b.pending_count > 0) ? (b.pending_count + " file(s) remaining to upload") : "All selected folders backed up");
      if (b.running) {
        if ((b.queue_total || 0) > 0) {
          var totalInRun = b.queue_total;
          var posInRun = Math.min((b.queue_done_in_run || 0) + 1, Math.max(totalInRun, 1));
          statusMsg = "Uploading " + posInRun + " / " + totalInRun + " (" + (b.pending_count || 0) + " left): " + (b.current_file || "");
        } else {
          statusMsg = b.state_label || "Scanning...";
        }
      }
      el("backup-current-file").textContent = statusMsg;
      var recEl = el("set-local-record-info");
      if (recEl) {
        recEl.textContent = "Local Record: " + (b.total_uploaded_count || 0) + " uploaded files saved on this " + (state.isDesktop ? "PC" : "phone");
      }

      if (!pollOnly && state.settings) {
        el("bk-photos").checked = !!state.settings.backup_photos;
        el("bk-videos").checked = !!state.settings.backup_videos;
        el("bk-audio").checked = !!state.settings.backup_audio;
        el("bk-docs").checked = !!state.settings.backup_docs;
        if (el("bk-json-receipts")) {
          el("bk-json-receipts").checked = state.settings.upload_json_receipts !== false;
        }
        el("bk-auto-split").checked = !!state.settings.auto_split_backup;
        el("bk-split-mb").value = state.settings.split_threshold_mb || 1900;
        el("bk-upload-network").value = state.settings.upload_network || (state.settings.backup_wifi_only ? "wifi_only" : "wifi_and_mobile");
        el("bk-upload-mode").value = state.settings.upload_mode || "original";
        el("bk-provider").value = state.settings.upload_provider || "mtproto";
        el("bk-route-mode").value = state.settings.bot_route_mode || "auto";
        el("bk-bot-chat").value = state.settings.bot_chat_id || "";
        el("bk-bot-token").value = state.settings.bot_token || "";
        el("bk-bot-url").value = state.settings.bot_api_url || "";
        el("bk-cloud-bot-token").value = state.settings.cloud_bot_token || "";
        syncBackupProviderVisibility();
        syncFolderDraftFromSettings();
        loadBackupFolders();
      }

      var rec = el("bk-recent-list");
      rec.innerHTML = "";
      if (!b.recent || b.recent.length === 0) {
        rec.innerHTML = '<p class="muted small">No backups recorded yet.</p>';
      } else {
        b.recent.slice(0, 20).forEach(function (r) {
          var row = document.createElement("div");
          row.className = "row-between";
          row.style.padding = "6px 0";
          row.style.borderBottom = "1px solid var(--border)";
          row.innerHTML = '<div style="min-width:0;flex:1;"><div class="chat-title">' + escapeHtml(r.name) + '</div>' +
            '<div class="muted small">' + fmtBytes(r.size) + ' • ' + escapeHtml(r.message) + '</div></div>' +
            '<span class="badge ' + (r.status === "ok" ? "ok" : "err") + '">' + r.status + '</span>';
          rec.appendChild(row);
        });
      }
    }).catch(function () {});
  }

  el("btn-grant-perms").onclick = function () {
    api("/api/device/permissions", { method: "POST" }).then(function () {
      setTimeout(refreshBackupStatus, 1500);
    });
  };

  function syncBackupProviderVisibility() {
    var p = el("bk-provider").value;
    el("bk-mtproto-target").classList.toggle("hidden", p !== "mtproto");
    el("bk-bot-fields").classList.toggle("hidden", p !== "bot_api");
  }

  el("bk-provider").onchange = function () {
    syncBackupProviderVisibility();
    if (!state.settings) return;
    state.settings.upload_provider = this.value;
    if (this.value === "bot_api" && !el("bk-bot-url").value.trim()) {
      runBotDiscover(true);
    }
    saveConfigObj(state.settings).then(refreshBackupStatus);
  };

  function runBotDiscover(silent) {
    if (!silent) showToast("Searching Wi-Fi for Local Bot API server...", "");
    return api("/api/bot/discover", { method: "POST" }).then(function (d) {
      var list = d.servers || [];
      var bkBox = el("bk-bot-discovered");
      var setBox = el("set-bot-discovered");
      bkBox.innerHTML = "";
      setBox.innerHTML = "";
      if (list.length === 0) {
        bkBox.classList.add("hidden");
        setBox.classList.add("hidden");
        if (!silent) showToast("No Local Bot API server found on Wi-Fi", "err");
        return;
      }
      if (list.length === 1) {
        el("bk-bot-url").value = list[0].url;
        el("set-bot-url").value = list[0].url;
        if (state.settings) {
          state.settings.bot_api_url = list[0].url;
          saveConfigObj(state.settings);
        }
        showToast("Auto-detected: " + list[0].url, "ok");
      }
      [bkBox, setBox].forEach(function (box) {
        box.classList.remove("hidden");
        list.forEach(function (srv) {
          var b = document.createElement("button");
          b.type = "button";
          b.className = "chip active";
          b.textContent = srv.url;
          b.onclick = function () {
            el("bk-bot-url").value = srv.url;
            el("set-bot-url").value = srv.url;
            showToast("Selected " + srv.url, "ok");
          };
          box.appendChild(b);
        });
      });
    }).catch(function (e) {
      if (!silent) showToast(e.message, "err");
    });
  }

  el("btn-bk-detect-bot").onclick = function () { runBotDiscover(false); };
  el("btn-set-detect-bot").onclick = function () { runBotDiscover(false); };

  function testBotConnection(urlVal, tokVal, chatVal) {
    showToast("Testing Bot API & Channel...", "");
    return api("/api/bot/test", {
      method: "POST",
      json: { bot_api_url: urlVal.trim(), bot_token: tokVal.trim(), chat_id: chatVal.trim() }
    }).then(function (d) {
      showToast(d.message, "ok");
    }).catch(function (e) {
      showToast(e.message, "err");
    });
  }

  el("btn-bk-test-bot").onclick = function () {
    testBotConnection(el("bk-bot-url").value, el("bk-bot-token").value, el("bk-bot-chat").value);
  };
  el("btn-bk-test-cloud").onclick = function () {
    testBotConnection("", el("bk-cloud-bot-token").value, el("bk-bot-chat").value);
  };
  el("btn-set-test-bot").onclick = function () {
    testBotConnection(el("set-bot-url").value, el("set-bot-token").value, el("set-bot-chat").value);
  };
  el("btn-set-test-cloud").onclick = function () {
    testBotConnection("", el("set-cloud-bot-token").value, el("set-bot-chat").value);
  };

  function collectBkBotFields() {
    state.settings.upload_provider = "bot_api";
    state.settings.bot_route_mode = el("bk-route-mode").value || "auto";
    state.settings.bot_chat_id = el("bk-bot-chat").value.trim();
    state.settings.bot_token = el("bk-bot-token").value.trim();
    state.settings.bot_api_url = el("bk-bot-url").value.trim();
    state.settings.cloud_bot_token = el("bk-cloud-bot-token").value.trim();
    el("set-upload-provider").value = "bot_api";
    el("set-route-mode").value = state.settings.bot_route_mode;
    el("set-bot-chat").value = state.settings.bot_chat_id;
    el("set-bot-token").value = state.settings.bot_token;
    el("set-bot-url").value = state.settings.bot_api_url;
    el("set-cloud-bot-token").value = state.settings.cloud_bot_token;
  }

  el("btn-bk-save-bot").onclick = function () {
    if (!state.settings) return;
    collectBkBotFields();
    saveConfigObj(state.settings).then(function () {
      showToast("Dual-Bot & Channel ID saved!", "ok");
      refreshBackupStatus(false);
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("bk-enabled").onchange = function () {
    if (!state.settings) return;
    if (el("bk-provider").value === "bot_api") {
      collectBkBotFields();
      if (this.checked && ((!state.settings.bot_token && !state.settings.cloud_bot_token) || !state.settings.bot_chat_id)) {
        if (state.auth && state.auth.state === "authorized") {
          state.settings.upload_provider = "mtproto";
          el("bk-provider").value = "mtproto";
          syncBackupProviderVisibility();
          showToast("No Bot credentials yet — starting backup via MTProto!", "ok");
        } else {
          this.checked = false;
          showToast("Enter Bot Token (#1 or #2) and Channel ID first!", "err");
          return;
        }
      }
    }
    state.settings.backup_enabled = this.checked;
    state.settings.backup_user_paused = !this.checked;
    saveConfigObj(state.settings).then(function () { refreshBackupStatus(false); });
  };

  el("btn-pick-backup-chat").onclick = function () {
    openChannelPicker(setBackupChannel);
  };

  function setBackupChannel(d) {
    if (!state.settings) return;
    state.settings.backup_chat_id = d.id;
    state.settings.backup_chat_title = d.title;
    if (!state.settings.backup_enabled && !state.settings.backup_user_paused && state.settings.upload_provider === "mtproto") {
      state.settings.backup_enabled = true;
    }
    saveConfigObj(state.settings).then(function () {
      showToast("Backup target: " + d.title, "ok");
      refreshBackupStatus();
      renderDialogs();
    });
  }

  var bkFolderDraft = {
    mode: "all_except_excluded",
    include: [],
    exclude: [],
    discovered: [],
    dirty: false
  };

  function normFolderSlash(s) {
    return String(s || "").trim().replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  }

  function jsFolderRuleMatches(bucketLc, dirLc, rawRule) {
    var rule = normFolderSlash(rawRule);
    if (!rule) return false;
    var wildcardSub = false;
    if (rule.slice(-2) === "/*") {
      wildcardSub = true;
      rule = rule.slice(0, -2).replace(/\/+$/, "");
    }
    if (!rule) return false;
    if (rule.indexOf("/") !== -1) {
      var exactOrSuffix = (dirLc === rule) || (dirLc.length > rule.length && dirLc.slice(-(rule.length + 1)) === "/" + rule);
      if (wildcardSub) {
        return exactOrSuffix || dirLc.indexOf(rule + "/") === 0;
      }
      return exactOrSuffix;
    }
    if (bucketLc === rule || bucketLc.indexOf(rule) !== -1) return true;
    var segs = dirLc.split("/");
    for (var i = 0; i < segs.length; i++) {
      if (segs[i] === rule || segs[i].indexOf(rule) !== -1) return true;
    }
    return false;
  }

  function isFolderIncludedInDraft(f) {
    var bLc = String(f.name || "").toLowerCase();
    var dLc = normFolderSlash(f.folder_path || "");
    for (var i = 0; i < bkFolderDraft.exclude.length; i++) {
      if (jsFolderRuleMatches(bLc, dLc, bkFolderDraft.exclude[i])) return false;
    }
    if (bkFolderDraft.mode === "only_selected") {
      for (var j = 0; j < bkFolderDraft.include.length; j++) {
        if (jsFolderRuleMatches(bLc, dLc, bkFolderDraft.include[j])) return true;
      }
      return false;
    }
    return true;
  }

  function syncFolderDraftFromSettings() {
    if (!state.settings) return;
    var inc = (state.settings.backup_folders || []).slice();
    var exc = (state.settings.excluded_folders || []).slice();
    var mode = state.settings.backup_folder_mode || (inc.length > 0 ? "only_selected" : "all_except_excluded");
    bkFolderDraft.mode = mode;
    bkFolderDraft.include = inc;
    bkFolderDraft.exclude = exc;
    bkFolderDraft.dirty = false;
    el("bk-folder-mode").value = mode;
    el("bk-folder-dirty-note").classList.add("hidden");
  }

  function markFolderDraftDirty() {
    bkFolderDraft.dirty = true;
    el("bk-folder-dirty-note").classList.remove("hidden");
  }

  function toggleDiscoveredFolder(f, wantChecked) {
    var exactPath = f.folder_path;
    var exactNorm = normFolderSlash(exactPath);
    var bLc = String(f.name || "").toLowerCase();
    var dLc = exactNorm;
    if (wantChecked) {
      bkFolderDraft.exclude = bkFolderDraft.exclude.filter(function (r) {
        return !jsFolderRuleMatches(bLc, dLc, r);
      });
      if (bkFolderDraft.mode === "only_selected" && !isFolderIncludedInDraft(f)) {
        bkFolderDraft.include.push(exactPath);
      }
    } else {
      if (bkFolderDraft.mode === "only_selected") {
        bkFolderDraft.include = bkFolderDraft.include.filter(function (r) {
          return normFolderSlash(r) !== exactNorm;
        });
        if (isFolderIncludedInDraft(f)) {
          bkFolderDraft.exclude.push(exactPath);
        }
      } else {
        if (isFolderIncludedInDraft(f)) {
          bkFolderDraft.exclude.push(exactPath);
        }
      }
    }
    markFolderDraftDirty();
    renderBackupFolderPicker();
  }

  function renderCustomRuleChips() {
    var box = el("bk-custom-rules-chips");
    if (!box) return;
    box.innerHTML = "";
    var discNorms = {};
    bkFolderDraft.discovered.forEach(function (f) {
      discNorms[normFolderSlash(f.folder_path)] = true;
    });
    function appendChips(list, kind) {
      list.forEach(function (rule, idx) {
        if (discNorms[normFolderSlash(rule)]) return;
        var chip = document.createElement("button");
        chip.type = "button";
        chip.className = "chip " + (kind === "include" ? "rule-include" : "rule-exclude");
        var label = (kind === "include" ? "Include: " : "Exclude: ") + rule + " ×";
        chip.textContent = label;
        chip.onclick = function () {
          if (kind === "include") {
            bkFolderDraft.include.splice(idx, 1);
          } else {
            bkFolderDraft.exclude.splice(idx, 1);
          }
          markFolderDraftDirty();
          renderBackupFolderPicker();
        };
        box.appendChild(chip);
      });
    }
    appendChips(bkFolderDraft.include, "include");
    appendChips(bkFolderDraft.exclude, "exclude");
  }

  function renderBackupFolderPicker() {
    var listEl = el("bk-folder-list");
    var sumEl = el("bk-folder-summary");
    if (!listEl || !sumEl) return;
    var q = (el("bk-folder-search") ? el("bk-folder-search").value : "").trim().toLowerCase();
    var allFolders = bkFolderDraft.discovered || [];
    var incCount = 0;
    var excCount = 0;
    allFolders.forEach(function (f) {
      if (isFolderIncludedInDraft(f)) incCount++;
      else excCount++;
    });

    if (allFolders.length === 0) {
      sumEl.textContent = bkFolderDraft.mode === "only_selected"
        ? "Only Selected mode (" + bkFolderDraft.include.length + " custom rule(s))"
        : "All Folders mode (" + bkFolderDraft.exclude.length + " excluded rule(s))";
    } else if (bkFolderDraft.mode === "only_selected") {
      sumEl.textContent = incCount + " of " + allFolders.length + " folders selected for backup";
    } else {
      sumEl.textContent = incCount + " of " + allFolders.length + " folders will back up (" + excCount + " excluded)";
    }

    listEl.innerHTML = "";
    var visible = allFolders.filter(function (f) {
      if (!q) return true;
      return String(f.name || "").toLowerCase().indexOf(q) !== -1 ||
        String(f.folder_path || "").toLowerCase().indexOf(q) !== -1;
    });

    if (visible.length === 0) {
      var emptyMsg = document.createElement("div");
      emptyMsg.className = "muted small";
      emptyMsg.style.padding = "10px";
      emptyMsg.textContent = allFolders.length === 0
        ? "No device media folders found yet (grant Media permission or add a custom folder below)."
        : "No folders match your search.";
      listEl.appendChild(emptyMsg);
    } else {
      visible.forEach(function (f) {
        var isOn = isFolderIncludedInDraft(f);
        var row = document.createElement("div");
        row.className = "folder-pick-row";

        var meta = document.createElement("div");
        meta.className = "folder-pick-meta";

        var nameEl = document.createElement("div");
        nameEl.className = "folder-pick-name";
        nameEl.textContent = f.name || "Folder";

        var pathEl = document.createElement("div");
        pathEl.className = "folder-pick-path";
        pathEl.textContent = (f.count || 0) + " items • " + fmtBytes(f.total_bytes || 0) + " • " + (f.folder_path || "");
        pathEl.title = f.folder_path || "";

        meta.appendChild(nameEl);
        meta.appendChild(pathEl);

        var right = document.createElement("div");
        right.className = "folder-pick-right";

        var badge = document.createElement("span");
        badge.className = "badge " + (isOn ? "ok" : "err");
        badge.textContent = isOn ? "Backup" : "Skip";

        var sw = document.createElement("label");
        sw.className = "switch";
        var cb = document.createElement("input");
        cb.type = "checkbox";
        cb.checked = isOn;
        cb.onchange = function () {
          toggleDiscoveredFolder(f, this.checked);
        };
        var sl = document.createElement("span");
        sl.className = "slider";
        sw.appendChild(cb);
        sw.appendChild(sl);

        right.appendChild(badge);
        right.appendChild(sw);

        row.appendChild(meta);
        row.appendChild(right);
        listEl.appendChild(row);
      });
    }
    renderCustomRuleChips();
  }

  function loadBackupFolders() {
    var listEl = el("bk-folder-list");
    if (listEl && bkFolderDraft.discovered.length === 0) {
      el("bk-folder-summary").textContent = "Scanning device folders...";
    }
    var extraPaths = [];
    bkFolderDraft.include.concat(bkFolderDraft.exclude).forEach(function (r) {
      if (r && (r.indexOf("/") !== -1 || r.indexOf("\\") !== -1)) {
        extraPaths.push(r);
      }
    });
    var qs = extraPaths.length > 0 ? ("?extra=" + encodeURIComponent(extraPaths.join("|"))) : "";
    api("/api/backup/folders" + qs).then(function (d) {
      bkFolderDraft.discovered = d.folders || [];
      if (!bkFolderDraft.dirty) {
        if (d.mode) {
          bkFolderDraft.mode = d.mode;
          el("bk-folder-mode").value = d.mode;
        }
        if (d.backup_folders) bkFolderDraft.include = d.backup_folders.slice();
        if (d.excluded_folders) bkFolderDraft.exclude = d.excluded_folders.slice();
      }
      renderBackupFolderPicker();
    }).catch(function () {
      if (el("bk-folder-summary")) {
        el("bk-folder-summary").textContent = "Could not load folders";
      }
    });
  }

  el("bk-folder-mode").onchange = function () {
    bkFolderDraft.mode = this.value || "all_except_excluded";
    if (bkFolderDraft.mode === "only_selected" && bkFolderDraft.include.length === 0 && bkFolderDraft.discovered.length > 0) {
      showToast("Pick folders below to include, or tap Include All", "");
    }
    markFolderDraftDirty();
    renderBackupFolderPicker();
  };

  el("bk-folder-search").oninput = function () {
    renderBackupFolderPicker();
  };

  el("btn-bk-folders-refresh").onclick = function () {
    loadBackupFolders();
    showToast("Refreshing device folders...", "");
  };

  el("btn-bk-folders-all").onclick = function () {
    bkFolderDraft.exclude = [];
    if (bkFolderDraft.mode === "only_selected") {
      bkFolderDraft.discovered.forEach(function (f) {
        if (!isFolderIncludedInDraft(f)) {
          bkFolderDraft.include.push(f.folder_path);
        }
      });
    }
    markFolderDraftDirty();
    renderBackupFolderPicker();
    showToast("All folders set to Backup", "ok");
  };

  el("btn-bk-folders-none").onclick = function () {
    bkFolderDraft.mode = "only_selected";
    el("bk-folder-mode").value = "only_selected";
    bkFolderDraft.include = [];
    bkFolderDraft.exclude = [];
    markFolderDraftDirty();
    renderBackupFolderPicker();
    showToast("Cleared! Toggle only the folders you want backed up.", "");
  };

  el("btn-bk-folders-no-ss").onclick = function () {
    var matchedAny = false;
    bkFolderDraft.discovered.forEach(function (f) {
      var text = (String(f.name || "") + " " + String(f.folder_path || "")).toLowerCase();
      if (text.indexOf("screenshot") !== -1) {
        matchedAny = true;
        toggleDiscoveredFolder(f, false);
      }
    });
    if (!matchedAny) {
      var exists = bkFolderDraft.exclude.some(function (r) { return r.toLowerCase() === "screenshots"; });
      if (!exists) bkFolderDraft.exclude.push("Screenshots");
      markFolderDraftDirty();
      renderBackupFolderPicker();
    }
    showToast("Screenshots excluded (tap Apply Backup Settings to save)", "ok");
  };

  el("btn-bk-add-custom-folder").onclick = function () {
    var inp = el("bk-custom-folder-input");
    var act = el("bk-custom-folder-action").value || "exclude";
    var raw = (inp.value || "").trim();
    if (!raw) {
      showToast("Enter a folder path or folder name", "err");
      return;
    }
    var val = raw;
    if ((val.indexOf("/") !== -1 || val.indexOf("\\") !== -1) && val.slice(-1) !== "*") {
      val = val.replace(/[\/\\]+$/, "") + (val.indexOf("\\") !== -1 ? "\\*" : "/*");
    }
    if (act === "include") {
      if (bkFolderDraft.mode !== "only_selected") {
        bkFolderDraft.exclude = bkFolderDraft.exclude.filter(function (r) {
          return normFolderSlash(r) !== normFolderSlash(val) && normFolderSlash(r) !== normFolderSlash(raw);
        });
      }
      if (!bkFolderDraft.include.some(function (r) { return normFolderSlash(r) === normFolderSlash(val); })) {
        bkFolderDraft.include.push(val);
      }
    } else {
      if (!bkFolderDraft.exclude.some(function (r) { return normFolderSlash(r) === normFolderSlash(val); })) {
        bkFolderDraft.exclude.push(val);
      }
    }
    inp.value = "";
    markFolderDraftDirty();
    loadBackupFolders();
    showToast("Added custom folder rule (tap Apply Backup Settings)", "ok");
  };

  el("btn-bk-whole-phone").onclick = function () {
    el("bk-photos").checked = true;
    el("bk-videos").checked = true;
    el("bk-audio").checked = true;
    el("bk-docs").checked = true;
    bkFolderDraft.mode = "all_except_excluded";
    el("bk-folder-mode").value = "all_except_excluded";
    bkFolderDraft.include = [];
    bkFolderDraft.exclude = [];
    markFolderDraftDirty();
    renderBackupFolderPicker();
    showToast("Whole-Phone Preset selected! Tap Apply Backup Settings.", "ok");
  };

  el("btn-save-backup-rules").onclick = function () {
    if (!state.settings) return;
    state.settings.backup_photos = el("bk-photos").checked;
    state.settings.backup_videos = el("bk-videos").checked;
    state.settings.backup_audio = el("bk-audio").checked;
    state.settings.backup_docs = el("bk-docs").checked;
    if (el("bk-json-receipts")) {
      state.settings.upload_json_receipts = !!el("bk-json-receipts").checked;
    }
    state.settings.auto_split_backup = el("bk-auto-split").checked;
    state.settings.split_threshold_mb = Math.max(5, parseInt(el("bk-split-mb").value, 10) || 1900);
    state.settings.upload_network = el("bk-upload-network").value || "wifi_and_mobile";
    state.settings.backup_wifi_only = state.settings.upload_network === "wifi_only";
    state.settings.upload_mode = el("bk-upload-mode").value;
    state.settings.backup_folder_mode = bkFolderDraft.mode || "all_except_excluded";
    state.settings.backup_folders = bkFolderDraft.include.slice();
    state.settings.excluded_folders = bkFolderDraft.exclude.slice();
    saveConfigObj(state.settings).then(function () {
      bkFolderDraft.dirty = false;
      el("bk-folder-dirty-note").classList.add("hidden");
      showToast("Backup rules saved", "ok");
      refreshBackupStatus(false);
    });
  };

  if (el("btn-sync-cloud-json")) {
    el("btn-sync-cloud-json").onclick = function (e) {
      var full = !!(e && e.shiftKey);
      showToast("Scanning Telegram for .tvbackup.json receipts...", "");
      api("/api/backup/sync_cloud", { method: "POST", json: { force_full: full } })
        .then(function (d) {
          showToast("Cloud sync complete: " + (d.imported || 0) + " new file(s) synced (" + (d.scanned || 0) + " msgs checked)", "ok");
          refreshBackupStatus(false);
        })
        .catch(function (err) { showToast(err.message, "err"); });
    };
  }

  if (el("btn-build-channel-json")) {
    el("btn-build-channel-json").onclick = function () {
      showToast("Scanning all images, videos, docs & files in selected channel...", "");
      api("/api/backup/build_manifest", { method: "POST" })
        .then(function () {
          refreshBackupStatus(true);
        })
        .catch(function (err) { showToast(err.message, "err"); });
    };
  }

  el("btn-backup-now").onclick = function () {
    var prep = Promise.resolve();
    if (state.settings && el("bk-provider").value === "bot_api") {
      collectBkBotFields();
      prep = saveConfigObj(state.settings);
    }
    prep.then(function () {
      return api("/api/backup/scan", { method: "POST" });
    }).then(function () {
      showToast("Backup scan started", "ok");
      setTimeout(function () { refreshBackupStatus(true); }, 800);
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("btn-backup-retry").onclick = function () {
    api("/api/backup/retry", { method: "POST" }).then(function () {
      showToast("Retrying failed uploads", "ok");
      setTimeout(refreshBackupStatus, 800);
    });
  };

  // ---- TELEFY CLOUD DRIVE, AES VAULT, PHONE FILES & CLEANER ----
  function switchDriveSub(sub) {
    state.driveSub = sub || "cloud";
    var btns = document.querySelectorAll("#drive-subtabs .subtab-btn");
    for (var i = 0; i < btns.length; i++) {
      btns[i].classList.toggle("active", btns[i].getAttribute("data-sub") === state.driveSub);
    }
    el("drive-cloud-view").classList.toggle("hidden", state.driveSub !== "cloud");
    el("drive-vault-view").classList.toggle("hidden", state.driveSub !== "vault");
    el("drive-files-view").classList.toggle("hidden", state.driveSub !== "files");
    el("drive-cleaner-view").classList.toggle("hidden", state.driveSub !== "cleaner");

    if (state.driveSub === "cloud") loadCloudFolder();
    else if (state.driveSub === "vault") loadVaultView();
    else if (state.driveSub === "files") loadPhoneFiles(state.fmPath || "");
    else if (state.driveSub === "cleaner") loadCleaner();
  }

  var subBtns = document.querySelectorAll("#drive-subtabs .subtab-btn");
  for (var i = 0; i < subBtns.length; i++) {
    subBtns[i].onclick = function () { switchDriveSub(this.getAttribute("data-sub")); };
  }

  function loadCloudFolder() {
    var url = "/api/drive/folder?folder_id=" + encodeURIComponent(state.driveFolderId || "root") +
      "&vault=0&q=" + encodeURIComponent(state.driveSearch || "");
    api(url).then(function (d) {
      state.driveData = d.drive;
      renderCloudDrive();
    }).catch(function (e) { showToast(e.message, "err"); });
  }

  function renderCloudDrive() {
    var dr = state.driveData;
    if (!dr) return;
    var crumbs = el("drive-crumbs");
    crumbs.innerHTML = "";
    (dr.breadcrumbs || []).forEach(function (c) {
      var b = document.createElement("button");
      b.className = "chip" + (c.id === state.driveFolderId ? " active" : "");
      b.textContent = c.name;
      b.onclick = function () {
        state.driveFolderId = c.id;
        state.driveSearch = "";
        el("drive-search").value = "";
        loadCloudFolder();
      };
      crumbs.appendChild(b);
    });

    var fgrid = el("drive-folders-grid");
    fgrid.innerHTML = "";
    (dr.subfolders || []).forEach(function (f) {
      var card = document.createElement("div");
      card.className = "folder-card";
      card.style.borderLeftColor = f.color || "#3b82f6";
      var tag = f.is_tg_group ? "TG Group" : (f.linked_peer_id ? "Linked Chat" : "Folder");
      card.innerHTML = '<div class="folder-card-top"><span class="folder-name">📁 ' + escapeHtml(f.name) +
        '</span><button class="btn sm ghost fld-menu" style="padding:2px 7px;">⋮</button></div>' +
        '<span class="muted small">' + tag + '</span>';
      card.onclick = function () {
        if (f.linked_peer_id && !f.is_tg_group) {
          openChannelMedia(f.linked_peer_id, f.name);
        } else {
          state.driveFolderId = f.id;
          loadCloudFolder();
        }
      };
      card.querySelector(".fld-menu").onclick = function (e) {
        e.stopPropagation();
        var acts = [
          { title: "Open inside Drive", sub: "Upload & view Drive items in this folder", onClick: function () { state.driveFolderId = f.id; loadCloudFolder(); } },
          { title: "Rename Folder", sub: f.name, onClick: function () {
              var nn = prompt("New folder name:", f.name);
              if (nn) api("/api/drive/folder/update", { method: "POST", json: { id: f.id, name: nn } }).then(loadCloudFolder);
            }
          },
          { title: "Delete Folder", sub: "Keeps Telegram messages safe", onClick: function () {
              api("/api/drive/folder/delete", { method: "POST", json: { id: f.id } }).then(loadCloudFolder);
            }
          }
        ];
        if (f.linked_peer_id) {
          acts.unshift({ title: "Open Telegram Chat Media", sub: "View timeline & stream chat", onClick: function () { openChannelMedia(f.linked_peer_id, f.name); } });
        }
        openModal(f.name, acts, false);
      };
      fgrid.appendChild(card);
    });

    var flist = el("drive-files-list");
    flist.innerHTML = "";
    var files = dr.files || [];
    if (files.length === 0 && (dr.subfolders || []).length === 0) {
      flist.innerHTML = '<div class="empty-box"><p class="muted">No files yet. Tap + Upload Any File or + Folder.</p></div>';
      return;
    }
    renderDriveFileRows(flist, files, false);
  }

  function renderDriveFileRows(container, files, isVault) {
    files.forEach(function (f) {
      var row = document.createElement("div");
      row.className = "file-row";
      var ext = (f.name.split(".").pop() || "FILE").slice(0, 4).toUpperCase();
      var badge = (f.is_split ? (' <span class="badge info">SPLIT ×' + f.part_count + '</span>') : '') +
        (f.encrypted ? ' <span class="badge ok">AES-256</span>' : '');
      row.innerHTML = '<div class="file-ext">' + escapeHtml(ext) + '</div>' +
        '<div class="chat-info"><div class="chat-title">' + escapeHtml(f.name) + '</div>' +
        '<div class="chat-sub">' + fmtBytes(f.size) + badge + '</div></div>' +
        '<button class="btn sm ghost drv-open">Open</button>' +
        '<button class="btn sm primary drv-save">Save</button>' +
        '<button class="btn sm ghost drv-more" style="padding:7px 8px;">⋮</button>';
      row.querySelector(".drv-open").onclick = function () { openDriveItem(f); };
      row.querySelector(".drv-save").onclick = function () { saveDriveFile(f.id); };
      row.querySelector(".drv-more").onclick = function () {
        var opts = [
          { title: "Save to Phone Storage", sub: "Joins & decrypts automatically", onClick: function () { saveDriveFile(f.id); } },
          { title: "Remove from Drive Index", sub: "Does not delete Telegram backup", onClick: function () {
              api("/api/drive/file/delete", { method: "POST", json: { file_id: f.id } }).then(function () {
                if (isVault) loadVaultView(); else loadCloudFolder();
              });
            }
          }
        ];
        if (!isVault && state.driveData && state.driveData.all_folders) {
          opts.unshift({
            title: "Move to Another Folder",
            sub: "Organize cloud folder",
            onClick: function () {
              openModal("Move File To", state.driveData.all_folders.map(function (fld) {
                return {
                  title: fld.name,
                  sub: fld.id,
                  onClick: function () {
                    api("/api/drive/file/move", { method: "POST", json: { file_id: f.id, folder_id: fld.id } }).then(loadCloudFolder);
                  }
                };
              }), false);
            }
          });
        }
        openModal(f.name, opts, false);
      };
      container.appendChild(row);
    });
  }

  function openDriveItem(f) {
    var url = "/api/drive/file/" + encodeURIComponent(f.id) + "/stream?token=" + encodeURIComponent(TOKEN);
    var mime = (f.mime || "").toLowerCase();
    var kind = mime.indexOf("video/") === 0 ? "video" : (mime.indexOf("audio/") === 0 ? "audio" : (mime.indexOf("image/") === 0 ? "image" : "file"));
    if (kind === "file") {
      saveDriveFile(f.id);
      return;
    }
    var fakeItem = {
      __driveId: f.id,
      __directUrl: url,
      peer_id: f.peer_id,
      msg_id: (f.msg_ids && f.msg_ids[0]) || 0,
      kind: kind,
      file_name: f.name,
      mime_type: f.mime,
      size: f.size,
      from_document: f.encrypted || f.is_split,
      caption: f.encrypted ? "AES-256 Decrypted Stream" : (f.is_split ? "Multi-part Reassembled" : "")
    };
    state.lightboxList = [fakeItem];
    openLightboxAt(0);
  }

  function saveDriveFile(fileId) {
    showToast("Downloading, joining & saving to Downloads...", "");
    api("/api/drive/file/" + encodeURIComponent(fileId) + "/save", { method: "POST" }).then(function (d) {
      showToast("Saved: " + d.saved, "ok");
    }).catch(function (e) { showToast(e.message, "err"); });
  }

  el("drive-search").oninput = function () {
    state.driveSearch = this.value;
    loadCloudFolder();
  };

  el("btn-new-folder").onclick = function () {
    var colors = ["#3b82f6", "#10b981", "#f59e0b", "#ec4899", "#8b5cf6", "#06b6d4", "#ef4444", "#64748b"];
    var pickedColor = colors[0];
    el("modal-title").textContent = "New Cloud Folder";
    el("modal-search").classList.add("hidden");
    var body = el("modal-body");
    body.innerHTML =
      '<label class="field"><span>Folder Name</span><input id="m-fld-name" type="text" placeholder="e.g. Work Docs, Family Photos"></label>' +
      '<span class="muted small">Folder Color</span>' +
      '<div class="swatch-row" id="m-fld-swatches"></div>' +
      '<div class="toggle-row" style="margin-bottom:10px;"><span>Also create Private Telegram Group (solo)</span>' +
      '<label class="switch"><input id="m-fld-tg" type="checkbox"><span class="slider"></span></label></div>' +
      '<button id="m-fld-create" class="btn primary full">Create Folder</button>';
    var sw = el("m-fld-swatches");
    colors.forEach(function (c, idx) {
      var dot = document.createElement("button");
      dot.type = "button";
      dot.className = "swatch" + (idx === 0 ? " active" : "");
      dot.style.background = c;
      dot.onclick = function () {
        pickedColor = c;
        var all = sw.querySelectorAll(".swatch");
        for (var k = 0; k < all.length; k++) all[k].classList.remove("active");
        dot.classList.add("active");
      };
      sw.appendChild(dot);
    });
    el("modal-backdrop").classList.remove("hidden");
    el("m-fld-create").onclick = function () {
      var name = el("m-fld-name").value.trim();
      var createTg = el("m-fld-tg").checked;
      if (!name) return showToast("Enter a folder name", "err");
      el("m-fld-create").disabled = true;
      api("/api/drive/folder", {
        method: "POST",
        json: { name: name, parent_id: state.driveFolderId || "root", color: pickedColor, create_tg_group: createTg }
      }).then(function () {
        el("modal-backdrop").classList.add("hidden");
        showToast("Folder created!", "ok");
        loadCloudFolder();
      }).catch(function (e) {
        el("m-fld-create").disabled = false;
        showToast(e.message, "err");
      });
    };
  };

  el("btn-link-chat").onclick = function () {
    openChannelPicker(function (d) {
      api("/api/drive/folder/link", {
        method: "POST",
        json: { peer_id: d.id, name: d.title, color: avatarColor(d.id) }
      }).then(function () {
        showToast("Linked " + d.title + " to Cloud Drive!", "ok");
        loadCloudFolder();
      }).catch(function (e) { showToast(e.message, "err"); });
    });
  };

  el("btn-drive-upload").onclick = function () {
    var inp = el("inp-drive-upload");
    inp.value = "";
    inp.click();
  };
  el("btn-drive-upload-folder").onclick = function () {
    var inp = el("inp-drive-upload-folder");
    inp.value = "";
    inp.click();
  };
  el("drive-drop-hint").onclick = function () {
    el("btn-drive-upload").click();
  };

  function uploadFileListWithRelPaths(fileArr, isVault) {
    if (!fileArr || !fileArr.length) return Promise.resolve();
    var total = fileArr.length;
    showToast("Uploading " + total + " item(s)...", "");
    var done = 0;
    var chain = Promise.resolve();
    for (var i = 0; i < fileArr.length; i++) {
      (function (f) {
        chain = chain.then(function () {
          var fd = new FormData();
          fd.append("file", f);
          var rel = f.webkitRelativePath || f.__relPath || "";
          var url = "/api/drive/upload?folder_id=" + encodeURIComponent(state.driveFolderId || "root") +
            "&vault=" + (isVault ? "1" : "0") +
            (rel ? ("&rel_path=" + encodeURIComponent(rel)) : "");
          return apiUpload(url, fd).then(function () {
            done++;
            if (total > 2) showToast("Uploaded " + done + " / " + total + "...", "");
          });
        });
      })(fileArr[i]);
    }
    return chain.then(function () {
      showToast("Uploaded " + done + " file(s)!", "ok");
      if (isVault) loadVaultView(); else loadCloudFolder();
    }).catch(function (e) { showToast(e.message, "err"); });
  }

  el("inp-drive-upload").onchange = function () {
    var files = [];
    for (var i = 0; i < (this.files ? this.files.length : 0); i++) files.push(this.files[i]);
    uploadFileListWithRelPaths(files, false);
  };
  el("inp-drive-upload-folder").onchange = function () {
    var files = [];
    for (var i = 0; i < (this.files ? this.files.length : 0); i++) files.push(this.files[i]);
    uploadFileListWithRelPaths(files, false);
  };

  el("btn-drive-sync").onclick = function () {
    api("/api/drive/sync", { method: "POST" }).then(function () {
      showToast("Backed up Folder Index to Saved Messages!", "ok");
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  // ---- PRIVATE VAULT ----
  function loadVaultView() {
    api("/api/vault/status").then(function (d) {
      var v = d.vault || {};
      state.vaultUnlocked = !!v.unlocked;
      el("vault-locked-box").classList.toggle("hidden", state.vaultUnlocked);
      el("vault-unlocked-box").classList.toggle("hidden", !state.vaultUnlocked);
      el("btn-vault-unlock").textContent = v.has_password ? "Unlock Private Vault" : "Create Password & Open Vault";
      if (state.vaultUnlocked) {
        el("vault-count-label").textContent = (v.item_count || 0) + " AES-256 encrypted file(s)";
        api("/api/drive/folder?vault=1").then(function (fd) {
          var list = el("vault-files-list");
          list.innerHTML = "";
          var files = (fd.drive && fd.drive.files) || [];
          if (files.length === 0) {
            list.innerHTML = '<div class="empty-box"><p class="muted">Vault is empty. Tap + Encrypt Upload to store sensitive files with AES-256.</p></div>';
          } else {
            renderDriveFileRows(list, files, true);
          }
        });
      }
    });
  }

  el("btn-vault-unlock").onclick = function () {
    var pw = el("inp-vault-pass").value;
    if (!pw || pw.length < 4) return showToast("Enter at least 4 characters", "err");
    api("/api/vault/unlock", { method: "POST", json: { password: pw } }).then(function () {
      el("inp-vault-pass").value = "";
      showToast("Private Vault unlocked!", "ok");
      loadVaultView();
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("btn-vault-lock").onclick = function () {
    api("/api/vault/lock", { method: "POST" }).then(function () {
      showToast("Vault locked", "");
      loadVaultView();
    });
  };

  el("btn-vault-upload").onclick = function () {
    var inp = el("inp-vault-upload");
    inp.value = "";
    inp.click();
  };
  el("inp-vault-upload").onchange = function () {
    var files = this.files;
    if (!files || !files.length) return;
    var fd = new FormData();
    for (var i = 0; i < files.length; i++) fd.append("file", files[i]);
    showToast("Encrypting AES-256 & uploading to Vault...", "");
    apiUpload("/api/drive/upload?vault=1", fd).then(function () {
      showToast("Encrypted & stored safely!", "ok");
      loadVaultView();
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  // ---- PHONE FILE MANAGER & ZIP ARCHIVE TOOLS ----
  function loadPhoneFiles(dirPath) {
    state.fmPath = dirPath || "";
    api("/api/files/list?path=" + encodeURIComponent(state.fmPath) + "&q=" + encodeURIComponent(state.fmSearch || ""))
      .then(function (d) {
        state.fmPath = d.current_path || "";
        state.fmParent = d.parent_path || "";
        state.fmRoot = d.root_path || "/sdcard";
        state.fmEntries = d.entries || [];
        state.isDesktop = !!d.is_desktop;
        el("fm-cur-path").textContent = state.fmPath;
        el("fm-allfiles-banner").classList.toggle("hidden", !!d.has_all_files);
        el("btn-fm-up").disabled = !state.fmParent;
        if (d.shortcuts && d.shortcuts.length) {
          var sc = el("fm-shortcuts");
          sc.innerHTML = "";
          if (d.is_desktop) {
            var drvB = document.createElement("button");
            drvB.className = "chip";
            drvB.textContent = "This PC";
            drvB.onclick = function () { loadPhoneFiles("__drives__"); };
            sc.appendChild(drvB);
          }
          d.shortcuts.forEach(function (s) {
            var b = document.createElement("button");
            b.className = "chip";
            b.textContent = s.label;
            b.onclick = function () { loadPhoneFiles(s.path); };
            sc.appendChild(b);
          });
        }
        renderPhoneFiles();
      }).catch(function (e) { showToast(e.message, "err"); });
  }

  function renderPhoneFiles() {
    var list = el("fm-entries-list");
    list.innerHTML = "";
    if (!state.fmEntries || state.fmEntries.length === 0) {
      list.innerHTML = '<div class="empty-box"><p class="muted">Folder is empty (or grant All Files Access above to browse hidden system directories).</p></div>';
      return;
    }
    state.fmEntries.forEach(function (entry) {
      var row = document.createElement("div");
      row.className = "file-row";
      var icon = entry.is_dir ? "📁" : (entry.kind === "archive" ? "ZIP" : (entry.kind || "FILE").slice(0, 4).toUpperCase());
      var checked = !!state.fmSelected[entry.path];
      row.innerHTML =
        '<input type="checkbox" class="chk-row fm-chk" ' + (checked ? 'checked' : '') + '>' +
        '<div class="file-ext">' + escapeHtml(icon) + '</div>' +
        '<div class="chat-info" style="cursor:pointer;"><div class="chat-title">' + escapeHtml(entry.name) + '</div>' +
        '<div class="chat-sub">' + (entry.is_dir ? 'Folder' : fmtBytes(entry.size)) + '</div></div>' +
        (entry.is_dir ? '' : '<button class="btn sm ghost fm-more" style="padding:7px 9px;">⋮</button>');
      row.querySelector(".fm-chk").onclick = function (e) {
        e.stopPropagation();
        if (this.checked) state.fmSelected[entry.path] = true;
        else delete state.fmSelected[entry.path];
      };
      row.querySelector(".chat-info").onclick = function () {
        if (entry.is_dir) {
          loadPhoneFiles(entry.path);
        } else if (entry.name.toLowerCase().slice(-4) === ".zip") {
          inspectZipFile(entry.path, entry.name);
        } else if (entry.kind === "image") {
          openLocalImageLightbox(entry.path);
        } else {
          openFileActionsModal(entry);
        }
      };
      var more = row.querySelector(".fm-more");
      if (more) more.onclick = function (e) { e.stopPropagation(); openFileActionsModal(entry); };
      list.appendChild(row);
    });
  }

  function inspectZipFile(zipPath, name) {
    api("/api/files/zip/list?path=" + encodeURIComponent(zipPath)).then(function (d) {
      var rows = (d.entries || []).map(function (ze) {
        return { title: ze.name, sub: ze.is_dir ? "Directory" : (fmtBytes(ze.size) + " (compressed " + fmtBytes(ze.compressed_size) + ")"), onClick: function () {} };
      });
      rows.unshift({
        title: "📦 Extract Archive Here",
        sub: "Unzip into new folder next to " + name,
        onClick: function () {
          var dest = zipPath.replace(/\.zip$/i, "_extracted");
          api("/api/files/zip/extract", { method: "POST", json: { zip_path: zipPath, dest_dir: dest } }).then(function (ex) {
            showToast("Extracted " + ex.extracted + " file(s)!", "ok");
            loadPhoneFiles(state.fmPath);
          }).catch(function (e) { showToast(e.message, "err"); });
        }
      });
      openModal("ZIP: " + name, rows, false);
    }).catch(function (e) { showToast(e.message, "err"); });
  }

  function openFileActionsModal(entry) {
    var actions = [
      { title: "Upload to Cloud Drive", sub: "Save to current Drive folder (auto-splits large files)", onClick: function () {
          showToast("Uploading " + entry.name + "...", "");
          api("/api/drive/upload_local", { method: "POST", json: { path: entry.path, folder_id: state.driveFolderId || "root", vault: false } })
            .then(function () { showToast("Uploaded to Cloud!", "ok"); })
            .catch(function (e) { showToast(e.message, "err"); });
        }
      },
      { title: "Encrypt & Upload to Private Vault", sub: "AES-256-GCM before upload", onClick: function () {
          showToast("Encrypting & uploading " + entry.name + "...", "");
          api("/api/drive/upload_local", { method: "POST", json: { path: entry.path, vault: true } })
            .then(function () { showToast("Encrypted in Vault!", "ok"); })
            .catch(function (e) { showToast(e.message, "err"); });
        }
      },
      { title: state.isDesktop ? "Reveal in Explorer" : "Share via Android", sub: state.isDesktop ? "Open folder & select file" : "Open system share sheet", onClick: function () {
          api("/api/files/action", { method: "POST", json: { action: "share", path: entry.path } })
            .catch(function (e) { showToast(e.message, "err"); });
        }
      },
      { title: "Rename", sub: entry.name, onClick: function () {
          var nn = prompt("New name:", entry.name);
          if (nn) api("/api/files/action", { method: "POST", json: { action: "rename", path: entry.path, target: nn } })
            .then(function () { showToast("Renamed!", "ok"); loadPhoneFiles(state.fmPath); })
            .catch(function (e) { showToast(e.message, "err"); });
        }
      },
      { title: "Copy to Folder...", sub: "Enter destination directory", onClick: function () {
          var dst = prompt("Destination folder path:", (state.fmRoot || "/sdcard") + "/Download");
          if (dst) api("/api/files/action", { method: "POST", json: { action: "copy", path: entry.path, target: dst } })
            .then(function () { showToast("Copied!", "ok"); loadPhoneFiles(state.fmPath); })
            .catch(function (e) { showToast(e.message, "err"); });
        }
      },
      { title: "Delete File", sub: "Permanently remove from phone", onClick: function () {
          api("/api/files/action", { method: "POST", json: { action: "delete", path: entry.path } })
            .then(function () { showToast("Deleted!", "ok"); loadPhoneFiles(state.fmPath); })
            .catch(function (e) { showToast(e.message, "err"); });
        }
      }
    ];
    if (entry.name.toLowerCase().slice(-4) === ".zip") {
      actions.unshift({ title: "Inspect / Extract ZIP", sub: "View archive contents", onClick: function () { inspectZipFile(entry.path, entry.name); } });
    }
    openModal(entry.name, actions, false);
  }

  el("btn-fm-allfiles").onclick = function () {
    api("/api/files/all_access", { method: "POST" }).then(function () {
      showToast("Grant All Files Access, then tap Reload", "");
    });
  };
  el("btn-fm-up").onclick = function () { if (state.fmParent) loadPhoneFiles(state.fmParent); };
  el("btn-fm-refresh").onclick = function () { loadPhoneFiles(state.fmPath); };
  el("fm-search").oninput = function () { state.fmSearch = this.value; loadPhoneFiles(state.fmPath); };
  var fmJumps = document.querySelectorAll(".fm-jump");
  for (var i = 0; i < fmJumps.length; i++) {
    fmJumps[i].onclick = function () {
      var sub = this.getAttribute("data-sub");
      var base = state.fmRoot || "/sdcard";
      loadPhoneFiles(sub ? (base + "/" + sub) : base);
    };
  }
  el("btn-fm-mkdir").onclick = function () {
    var name = prompt("New folder name:");
    if (!name) return;
    api("/api/files/action", { method: "POST", json: { action: "mkdir", path: state.fmPath, target: name } })
      .then(function () { showToast("Created!", "ok"); loadPhoneFiles(state.fmPath); })
      .catch(function (e) { showToast(e.message, "err"); });
  };
  el("btn-fm-zip-sel").onclick = function () {
    var sel = Object.keys(state.fmSelected);
    if (!sel.length) return showToast("Select files using checkboxes first", "err");
    var zname = prompt("ZIP filename:", "Archive_" + Math.floor(Date.now() / 1000) + ".zip");
    if (!zname) return;
    var sep = (state.fmPath || "").indexOf("\\") !== -1 ? "\\" : "/";
    var baseDir = (state.fmPath && state.fmPath !== "This PC (Drives)") ? state.fmPath : (state.fmRoot || "/sdcard/Download");
    var outZip = baseDir + sep + (zname.slice(-4).toLowerCase() === ".zip" ? zname : zname + ".zip");
    api("/api/files/zip/create", { method: "POST", json: { paths: sel, out_zip: outZip } })
      .then(function (d) {
        state.fmSelected = {};
        showToast("Created ZIP with " + d.added + " file(s)!", "ok");
        loadPhoneFiles(state.fmPath);
      }).catch(function (e) { showToast(e.message, "err"); });
  };
  el("btn-fm-up-sel").onclick = function () {
    var sel = Object.keys(state.fmSelected);
    if (!sel.length) return showToast("Select files using checkboxes first", "err");
    showToast("Uploading " + sel.length + " file(s) to Cloud Drive...", "");
    var chain = Promise.resolve();
    sel.forEach(function (p) {
      chain = chain.then(function () {
        return api("/api/drive/upload_local", { method: "POST", json: { path: p, folder_id: state.driveFolderId || "root", vault: false } });
      });
    });
    chain.then(function () {
      state.fmSelected = {};
      showToast("All selected files uploaded!", "ok");
      renderPhoneFiles();
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  // ---- GLOBAL DRAG & DROP (WINDOWS NATIVE FOLDERS/FILES + BROWSER RECURSIVE) ----
  window.__tvDragOverlay = function (show) {
    var ov = el("global-drop-overlay");
    if (!ov) return;
    ov.classList.toggle("hidden", !show);
    var inVault = state.tab === "drive" && state.driveSub === "vault" && state.vaultUnlocked;
    el("drop-overlay-title").textContent = inVault
      ? "Drop Files or Folders into AES-256 Private Vault"
      : "Drop Files or Folders into Cloud Drive";
  };

  window.__tvDesktopDrop = function (paths) {
    if (!paths || !paths.length) return;
    var inVault = state.tab === "drive" && state.driveSub === "vault" && state.vaultUnlocked;
    var targetFolder = state.driveFolderId || "root";
    showToast("Uploading " + paths.length + " dropped item(s) (folders & files)...", "");
    api("/api/drive/drop_paths", {
      method: "POST",
      json: { paths: paths, folder_id: targetFolder, vault: inVault }
    }).then(function (d) {
      showToast("Uploaded " + (d.uploaded_files || 0) + " file(s) & " + (d.created_folders || 0) + " folder(s)!", "ok");
      if (inVault) loadVaultView();
      else {
        if (state.tab !== "drive") switchTab("drive");
        loadCloudFolder();
      }
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  (function setupHtmlDrop() {
    var dragDepth = 0;
    function readEntryRecursive(entry, prefix) {
      return new Promise(function (resolve) {
        if (!entry) return resolve([]);
        if (entry.isFile) {
          entry.file(function (f) {
            f.__relPath = prefix ? (prefix + "/" + f.name) : f.name;
            resolve([f]);
          }, function () { resolve([]); });
        } else if (entry.isDirectory) {
          var reader = entry.createReader();
          var allEntries = [];
          function readBatch() {
            reader.readEntries(function (batch) {
              if (!batch || batch.length === 0) {
                Promise.all(allEntries.map(function (ch) {
                  return readEntryRecursive(ch, prefix ? (prefix + "/" + entry.name) : entry.name);
                })).then(function (nested) {
                  var flat = [];
                  nested.forEach(function (a) { flat = flat.concat(a); });
                  resolve(flat);
                });
              } else {
                for (var i = 0; i < batch.length; i++) allEntries.push(batch[i]);
                readBatch();
              }
            }, function () { resolve([]); });
          }
          readBatch();
        } else {
          resolve([]);
        }
      });
    }

    document.addEventListener("dragenter", function (e) {
      if (e.dataTransfer && e.dataTransfer.types && e.dataTransfer.types.indexOf("Files") !== -1) {
        dragDepth++;
        window.__tvDragOverlay(true);
      }
    });
    document.addEventListener("dragover", function (e) {
      if (e.dataTransfer && e.dataTransfer.types && e.dataTransfer.types.indexOf("Files") !== -1) {
        e.preventDefault();
      }
    });
    document.addEventListener("dragleave", function () {
      dragDepth = Math.max(0, dragDepth - 1);
      if (dragDepth === 0) window.__tvDragOverlay(false);
    });
    document.addEventListener("drop", function (e) {
      dragDepth = 0;
      window.__tvDragOverlay(false);
      if (!e.dataTransfer) return;
      e.preventDefault();
      var inVault = state.tab === "drive" && state.driveSub === "vault" && state.vaultUnlocked;
      var items = e.dataTransfer.items;
      if (items && items.length && items[0].webkitGetAsEntry) {
        var promises = [];
        for (var i = 0; i < items.length; i++) {
          var ent = items[i].webkitGetAsEntry();
          if (ent) promises.push(readEntryRecursive(ent, ""));
        }
        Promise.all(promises).then(function (lists) {
          var allFiles = [];
          lists.forEach(function (l) { allFiles = allFiles.concat(l); });
          if (allFiles.length) uploadFileListWithRelPaths(allFiles, inVault);
        });
      } else if (e.dataTransfer.files && e.dataTransfer.files.length) {
        var fs = [];
        for (var j = 0; j < e.dataTransfer.files.length; j++) fs.push(e.dataTransfer.files[j]);
        uploadFileListWithRelPaths(fs, inVault);
      }
    });
  })();

  // ---- STORAGE CLEANER & DEVICE STORAGE SAVER ----
  function loadCleaner() {
    el("cleaner-summary-text").textContent = "Scanning internal storage, duplicates & backed-up files...";
    api("/api/cleaner/analyze").then(function (d) {
      state.cleanerData = d;
      var used = Math.max(0, (d.total_bytes || 0) - (d.free_bytes || 0));
      el("cleaner-summary-text").textContent = fmtBytes(d.free_bytes) + " free of " + fmtBytes(d.total_bytes) + " (" + fmtBytes(used) + " used)";
      var tot = Math.max(1, d.total_bytes || 1);
      var cats = [
        { label: "Photos (" + (d.images_count || 0) + ")", bytes: d.images_bytes || 0, color: "#3b82f6" },
        { label: "Videos (" + (d.videos_count || 0) + ")", bytes: d.videos_bytes || 0, color: "#8b5cf6" },
        { label: "Audio (" + (d.audio_count || 0) + ")", bytes: d.audio_bytes || 0, color: "#10b981" },
        { label: "Docs & APKs (" + ((d.docs_count || 0) + (d.apk_count || 0)) + ")", bytes: (d.docs_bytes || 0) + (d.apk_bytes || 0), color: "#f59e0b" },
        { label: "Archives (" + (d.archives_count || 0) + ")", bytes: d.archives_bytes || 0, color: "#ec4899" },
        { label: "TeleVault Cache (" + (d.cache_count || 0) + ")", bytes: d.cache_bytes || 0, color: "#06b6d4" }
      ];
      el("cleaner-bar").innerHTML = cats.map(function (c) {
        var pct = Math.max(0.5, (c.bytes * 100) / tot);
        return '<div class="storage-seg" style="width:' + pct.toFixed(1) + '%;background:' + c.color + '"></div>';
      }).join("");
      el("cleaner-cats").innerHTML = cats.map(function (c) {
        return '<div class="row-between" style="padding:3px 0;"><span><span style="display:inline-block;width:9px;height:9px;border-radius:50%;background:' + c.color + ';margin-right:6px;"></span>' +
          c.label + '</span><strong>' + fmtBytes(c.bytes) + '</strong></div>';
      }).join("");

      var bu = d.backed_up_files || [];
      el("cleaner-backedup-info").textContent = bu.length + " backed-up file(s) • Reclaimable: " + fmtBytes(d.backed_up_bytes || 0);
      el("btn-clean-backedup").classList.toggle("hidden", bu.length === 0);
      el("cleaner-backedup-list").innerHTML = "";
      bu.slice(0, 12).forEach(function (f) {
        var r = document.createElement("div");
        r.className = "row-between";
        r.innerHTML = '<span class="small" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">' + escapeHtml(f.name) + '</span><span class="muted small">' + fmtBytes(f.size) + '</span>';
        el("cleaner-backedup-list").appendChild(r);
      });

      var dups = d.duplicate_groups || [];
      el("cleaner-dup-info").textContent = dups.length + " duplicate group(s) • Reclaimable: " + fmtBytes(d.duplicate_bytes || 0);
      el("cleaner-dups-list").innerHTML = "";
      dups.forEach(function (grp) {
        var r = document.createElement("div");
        r.className = "row-between";
        r.style.padding = "5px 0";
        var fname = (grp.files[0] && grp.files[0].name) || "Duplicate";
        r.innerHTML = '<div style="min-width:0;flex:1;"><div class="chat-title">' + escapeHtml(fname) + '</div>' +
          '<div class="muted small">' + grp.files.length + ' identical copies • ' + fmtBytes(grp.size) + ' each</div></div>' +
          '<button class="btn sm danger">Keep 1</button>';
        r.querySelector("button").onclick = function () {
          var delPaths = grp.files.slice(1).map(function (x) { return x.path; });
          api("/api/cleaner/delete_paths", { method: "POST", json: { paths: delPaths } }).then(function (res) {
            showToast("Deleted " + res.deleted + " duplicate(s)!", "ok");
            loadCleaner();
          });
        };
        el("cleaner-dups-list").appendChild(r);
      });

      var large = d.large_files || [];
      el("cleaner-large-list").innerHTML = "";
      large.slice(0, 20).forEach(function (lf) {
        var r = document.createElement("div");
        r.className = "row-between";
        r.style.padding = "5px 0";
        r.innerHTML = '<div style="min-width:0;flex:1;"><div class="chat-title">' + escapeHtml(lf.name) + '</div>' +
          '<div class="muted small">' + fmtBytes(lf.size) + '</div></div>' +
          '<button class="btn sm ghost" style="margin-right:4px;">Cloud</button>' +
          '<button class="btn sm danger">Del</button>';
        var btns = r.querySelectorAll("button");
        btns[0].onclick = function () {
          showToast("Uploading " + lf.name + "...", "");
          api("/api/drive/upload_local", { method: "POST", json: { path: lf.path, folder_id: state.driveFolderId || "root" } })
            .then(function () { showToast("Uploaded to Cloud!", "ok"); })
            .catch(function (e) { showToast(e.message, "err"); });
        };
        btns[1].onclick = function () {
          api("/api/cleaner/delete_paths", { method: "POST", json: { paths: [lf.path] } }).then(function (res) {
            if (res.deleted > 0) { showToast("Deleted!", "ok"); loadCleaner(); }
            else showToast("Grant All Files Access in Phone Files tab to delete non-media files", "err");
          });
        };
        el("cleaner-large-list").appendChild(r);
      });
    }).catch(function (e) { showToast(e.message, "err"); });
  }

  el("btn-cleaner-refresh").onclick = loadCleaner;
  el("btn-clean-backedup").onclick = function () {
    if (!state.cleanerData || !state.cleanerData.backed_up_files) return;
    var paths = state.cleanerData.backed_up_files.map(function (x) { return x.path; });
    if (!confirm("Delete " + paths.length + " local photos/videos already backed up to Telegram?")) return;
    api("/api/cleaner/delete_paths", { method: "POST", json: { paths: paths } }).then(function (d) {
      showToast("Freed " + d.deleted + " local files!", "ok");
      loadCleaner();
    });
  };

  // ---- SETTINGS ----
  function fillSettingsForm(sdata) {
    var s = sdata.settings || {};
    applyTheme(s.theme || "dark");
    el("set-theme").value = s.theme || "dark";
    el("set-bk-enabled").checked = !!s.backup_enabled;
    el("set-upload-network").value = s.upload_network || (s.backup_wifi_only ? "wifi_only" : "wifi_and_mobile");
    el("set-bk-interval").value = s.backup_interval_mins || 5;
    el("set-silent-bg").checked = s.silent_background !== false;
    el("set-api-id").value = s.api_id || "";
    el("set-api-hash").value = s.api_hash || "";
    el("set-proxy").value = s.proxy_url || "";
    el("set-upload-provider").value = s.upload_provider || "mtproto";
    el("set-route-mode").value = s.bot_route_mode || "auto";
    el("set-bot-token").value = s.bot_token || "";
    el("set-bot-url").value = s.bot_api_url || "";
    el("set-bot-chat").value = s.bot_chat_id || "";
    el("set-cloud-bot-token").value = s.cloud_bot_token || "";
    el("set-custom-url").value = s.custom_upload_url || "";
    el("set-custom-key").value = s.custom_upload_api_key || "";
    el("set-ls-alias").value = s.localsend_alias || "";
    el("set-ls-host").value = s.localsend_target_host || "";
    el("set-ls-port").value = s.localsend_target_port || 53317;
    el("set-ls-scheme").value = s.localsend_target_scheme || "https";
    el("set-ls-pin").value = s.localsend_pin || "";
    el("set-lan-enabled").checked = !!s.local_api_enabled;
    el("set-web-access").checked = !!s.web_access_enabled;
    el("set-lan-port").value = s.local_api_port || 8787;
    el("set-lan-key").value = s.local_api_key || "";
    el("set-max-cache").value = s.max_cache_mb || 2048;
    el("set-cache-info").textContent = fmtBytes(sdata.cache_bytes || 0) + " (" + (sdata.cache_count || 0) + " items)";
    var lanUrlBase = "http://" + (sdata.local_ip || "127.0.0.1") + ":" + (s.local_api_port || 8787);
    el("set-lan-url").textContent = s.local_api_enabled ? ("Listening: " + lanUrlBase) : "Disabled";
    el("set-web-url").textContent = s.web_access_enabled
      ? ("Open in PC Browser: " + lanUrlBase + "/?key=" + (s.local_api_key || ""))
      : "Access Cloud Drive & Drag-Drop Upload from PC browser";
  }

  el("set-theme").onchange = function () {
    applyTheme(this.value);
    if (state.settings) {
      state.settings.theme = this.value;
      saveConfigObj(state.settings).catch(function () {});
    }
  };

  function saveConfigObj(cfg) {
    return api("/api/settings", { method: "POST", json: cfg }).then(function (d) {
      state.settings = d.settings;
      return d;
    });
  }

  el("set-bk-enabled").onchange = function () {
    if (!state.settings) return;
    state.settings.backup_enabled = this.checked;
    state.settings.backup_user_paused = !this.checked;
    state.settings.upload_network = el("set-upload-network").value || "wifi_and_mobile";
    state.settings.backup_wifi_only = state.settings.upload_network === "wifi_only";
    state.settings.backup_interval_mins = parseInt(el("set-bk-interval").value, 10) || 5;
    state.settings.silent_background = el("set-silent-bg").checked;
    saveConfigObj(state.settings).then(function () {
      showToast(state.settings.backup_enabled ? "24/7 Background Auto-Upload ON" : "Background Auto-Upload OFF", "ok");
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("btn-set-battery").onclick = function () {
    api("/api/device/battery", { method: "POST" }).then(function () {
      showToast("Select Allow for unrestricted 24/7 sync", "");
    });
  };

  el("btn-save-settings").onclick = function () {
    var cfg = Object.assign({}, state.settings || {});
    cfg.theme = el("set-theme").value || "dark";
    cfg.backup_enabled = el("set-bk-enabled").checked;
    cfg.backup_user_paused = !cfg.backup_enabled;
    cfg.upload_network = el("set-upload-network").value || "wifi_and_mobile";
    cfg.backup_wifi_only = cfg.upload_network === "wifi_only";
    cfg.backup_interval_mins = Math.max(1, parseInt(el("set-bk-interval").value, 10) || 5);
    cfg.silent_background = el("set-silent-bg").checked;
    cfg.api_id = parseInt(el("set-api-id").value, 10) || 0;
    cfg.api_hash = el("set-api-hash").value.trim();
    cfg.proxy_url = el("set-proxy").value.trim();
    cfg.upload_provider = el("set-upload-provider").value;
    cfg.bot_route_mode = el("set-route-mode").value || "auto";
    cfg.bot_token = el("set-bot-token").value.trim();
    cfg.bot_api_url = el("set-bot-url").value.trim();
    cfg.bot_chat_id = el("set-bot-chat").value.trim();
    cfg.cloud_bot_token = el("set-cloud-bot-token").value.trim();
    cfg.custom_upload_url = el("set-custom-url").value.trim();
    cfg.custom_upload_api_key = el("set-custom-key").value.trim();
    cfg.localsend_alias = el("set-ls-alias").value.trim() || "TeleVault Android";
    cfg.localsend_target_host = el("set-ls-host").value.trim();
    cfg.localsend_target_port = parseInt(el("set-ls-port").value, 10) || 53317;
    cfg.localsend_target_scheme = el("set-ls-scheme").value;
    cfg.localsend_pin = el("set-ls-pin").value.trim();
    cfg.local_api_enabled = el("set-lan-enabled").checked;
    cfg.web_access_enabled = el("set-web-access").checked;
    cfg.local_api_port = parseInt(el("set-lan-port").value, 10) || 8787;
    cfg.local_api_key = el("set-lan-key").value.trim();
    cfg.max_cache_mb = parseInt(el("set-max-cache").value, 10) || 2048;

    saveConfigObj(cfg).then(function () {
      showToast("All settings saved!", "ok");
      return api("/api/settings");
    }).then(fillSettingsForm).catch(function (e) {
      showToast(e.message, "err");
    });
  };

  el("btn-ls-discover").onclick = function () {
    el("btn-ls-discover").textContent = "Scanning...";
    el("btn-ls-discover").disabled = true;
    api("/api/localsend/discover", { method: "POST" }).then(function (d) {
      var list = el("ls-discovered-list");
      list.innerHTML = "";
      var devs = d.devices || [];
      if (devs.length === 0) {
        list.classList.add("hidden");
        showToast("No LocalSend or Bot API server found on LAN", "err");
        return;
      }
      list.classList.remove("hidden");
      devs.forEach(function (dev) {
        var b = document.createElement("button");
        b.className = "chip active";
        b.textContent = dev.alias;
        b.onclick = function () {
          if (dev.kind === "bot_api") {
            el("set-bot-url").value = dev.fingerprint;
            el("bk-bot-url").value = dev.fingerprint;
            el("set-upload-provider").value = "bot_api";
            showToast("Set Bot API URL: " + dev.fingerprint, "ok");
          } else {
            el("set-ls-host").value = dev.ip;
            el("set-ls-port").value = dev.port;
            el("set-ls-scheme").value = dev.scheme;
            showToast("Selected " + dev.alias, "ok");
          }
        };
        list.appendChild(b);
      });
    }).catch(function (e) {
      showToast(e.message, "err");
    }).finally(function () {
      el("btn-ls-discover").textContent = "Scan Wi-Fi Devices";
      el("btn-ls-discover").disabled = false;
    });
  };

  el("btn-ls-test").onclick = function () {
    api("/api/localsend/test", {
      method: "POST",
      json: {
        host: el("set-ls-host").value.trim(),
        port: parseInt(el("set-ls-port").value, 10) || 53317,
        scheme: el("set-ls-scheme").value
      }
    }).then(function (d) {
      showToast("Connected: " + d.device.alias + " (" + d.device.device_model + ")", "ok");
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("btn-clear-cache").onclick = function () {
    api("/api/cache/clear", { method: "POST" }).then(function (d) {
      showToast("Freed " + fmtBytes(d.freed_bytes), "ok");
      api("/api/settings").then(fillSettingsForm);
    });
  };

  el("btn-export-record").onclick = function () {
    var btn = el("btn-export-record");
    btn.disabled = true;
    btn.textContent = "Saving...";
    api("/api/backup/export", { method: "POST" }).then(function () {
      btn.disabled = false;
      btn.textContent = "Export";
      showToast("Saved to Download/TeleVault/TeleVault_Backup_Record.json", "ok");
    }).catch(function (e) {
      btn.disabled = false;
      btn.textContent = "Export";
      showToast(e.message, "err");
    });
  };

  el("btn-import-record").onclick = function () {
    var inp = el("inp-import-record");
    inp.value = "";
    inp.click();
  };

  el("inp-import-record").onchange = function () {
    var file = this.files && this.files[0];
    if (!file) return;
    var reader = new FileReader();
    reader.onload = function () {
      try {
        var parsed = JSON.parse(String(reader.result || "{}"));
        api("/api/backup/import", { method: "POST", json: parsed }).then(function (d) {
          showToast("Restored " + (d.added || 0) + " local backup records", "ok");
          refreshBackupStatus(true);
        }).catch(function (e) {
          showToast(e.message, "err");
        });
      } catch (err) {
        showToast("Invalid backup record JSON file", "err");
      }
    };
    reader.readAsText(file);
  };

  el("btn-toggle-logs").onclick = function () {
    var box = el("logs-box");
    box.classList.toggle("hidden");
    if (!box.classList.contains("hidden")) {
      api("/api/logs").then(function (d) {
        box.textContent = (d.logs || []).map(function (l) {
          return "[" + l.level + "] " + l.msg;
        }).join("\n") || "No logs yet.";
      });
    }
  };

  el("btn-logout").onclick = function () {
    if (!state.auth || state.auth.state !== "authorized") {
      refreshAuth();
      return;
    }
    api("/api/auth/logout", { method: "POST" }).then(function () {
      state.dialogs = [];
      state.mediaItems = [];
      refreshAuth();
    });
  };

  var secretBtns = document.querySelectorAll(".toggle-secret");
  for (var i = 0; i < secretBtns.length; i++) {
    secretBtns[i].onclick = function () {
      var target = el(this.getAttribute("data-target"));
      target.type = target.type === "password" ? "text" : "password";
      this.textContent = target.type === "password" ? "Show" : "Hide";
    };
  }

  // ---- MODAL PICKER ----
  function openChannelPicker(onPick) {
    function show(dialogs) {
      var items = (dialogs || []).filter(function (d) {
        return d.kind === "channel" || d.kind === "group" || d.kind === "saved";
      }).map(function (d) {
        return {
          title: d.title,
          sub: d.kind + (d.username ? " • @" + d.username : "") + (d.can_post ? " • Can Post" : " • Read Only"),
          searchText: (d.title + " " + (d.username || "") + " " + d.kind).toLowerCase(),
          onClick: function () { onPick(d); }
        };
      });
      openModal("Select Channel / Group", items, true);
    }
    if (state.dialogs && state.dialogs.length > 0) {
      show(state.dialogs);
    } else {
      api("/api/dialogs?refresh=false").then(function (d) {
        state.dialogs = d.dialogs || [];
        show(state.dialogs);
      }).catch(function () {
        show([]);
      });
    }
  }

  function openModal(title, rows, searchable) {
    el("modal-title").textContent = title;
    var searchInp = el("modal-search");
    var body = el("modal-body");
    searchInp.value = "";
    searchInp.classList.toggle("hidden", !searchable);

    function renderRows(q) {
      body.innerHTML = "";
      var filtered = rows.filter(function (r) {
        if (!q) return true;
        var hay = (r.searchText || (r.title + " " + (r.sub || ""))).toLowerCase();
        return hay.indexOf(q) !== -1;
      });
      if (filtered.length === 0) {
        body.innerHTML = '<div class="empty-box"><p class="muted">No matching channels or groups found.</p></div>';
        return;
      }
      filtered.forEach(function (r) {
        var row = document.createElement("div");
        row.className = "chat-card";
        row.innerHTML = '<div class="chat-info"><div class="chat-title">' + escapeHtml(r.title) +
          '</div><div class="chat-sub">' + escapeHtml(r.sub || "") + '</div></div>';
        row.onclick = function () {
          el("modal-backdrop").classList.add("hidden");
          r.onClick();
        };
        body.appendChild(row);
      });
    }

    searchInp.oninput = function () {
      renderRows((this.value || "").trim().toLowerCase());
    };
    renderRows("");
    el("modal-backdrop").classList.remove("hidden");
    if (searchable) {
      setTimeout(function () { searchInp.focus(); }, 120);
    }
  }

  el("modal-close").onclick = function () { el("modal-backdrop").classList.add("hidden"); };

  function escapeHtml(s) {
    return String(s || "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  window.addEventListener("tv-perms-updated", function () {
    refreshBackupStatus(true);
  });

  refreshAuth();
})();
