(function () {
  'use strict';
  var me = document.currentScript;
  var btn = document.getElementById('passkey-signin');
  var add = document.getElementById('passkey-add');
  if (!me || !(btn || add) || !window.PublicKeyCredential || !navigator.credentials) return;
  var base = new URL(me.src).pathname.replace(/\/static\/passkey\.js$/, '');
  var hint = document.getElementById('passkey-hint');
  var err = document.getElementById('passkey-error');
  if (btn) btn.hidden = false;
  if (add) add.hidden = false;
  if (hint) hint.hidden = false;

  function csrf() {
    var f = document.querySelector('input[name=csrf]');
    return f ? f.value : '';
  }
  function toBuf(s) {
    s = s.replace(/-/g, '+').replace(/_/g, '/');
    while (s.length % 4) s += '=';
    var bin = atob(s), out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out.buffer;
  }
  function toB64(buf) {
    var b = new Uint8Array(buf), s = '';
    for (var i = 0; i < b.length; i++) s += String.fromCharCode(b[i]);
    return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  }
  function post(path, body) {
    return fetch(base + path, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'content-type': 'application/json', 'x-csrf-token': csrf() },
      body: JSON.stringify(body || {})
    }).then(function (r) {
      return r.json().then(function (j) {
        if (!r.ok) throw new Error((j && j.error && j.error.message) || (err && err.dataset.failed) || '');
        return j;
      });
    });
  }
  function show(msg) {
    if (!err) return;
    err.textContent = msg;
    err.hidden = false;
  }

  function register() {
    if (err) err.hidden = true;
    add.disabled = true;
    post('/webauthn/register/options')
      .then(function (o) {
        var k = o.public_key;
        k.challenge = toBuf(k.challenge);
        k.user.id = toBuf(k.user.id);
        k.excludeCredentials = (k.excludeCredentials || []).map(function (c) {
          return { type: c.type, id: toBuf(c.id) };
        });
        return navigator.credentials.create({ publicKey: k });
      })
      .then(function (c) {
        var n = document.getElementById('passkey-name');
        return post('/webauthn/register', {
          id: c.id,
          client_data_json: toB64(c.response.clientDataJSON),
          attestation_object: toB64(c.response.attestationObject),
          name: n ? n.value : ''
        });
      })
      .then(function () {
        // A navigation, not reload(): a reload keeps the first request's
        // (empty) referrer, which the opener checks refuse without a click.
        window.location.assign(window.location.pathname + window.location.search);
      })
      .catch(function (e) {
        add.disabled = false;
        show(e && e.message ? e.message : (err && err.dataset.notAdded) || '');
      });
  }
  if (add) add.addEventListener('click', register);
  if (!btn) return;

  btn.addEventListener('click', function () {
    if (err) err.hidden = true;
    btn.disabled = true;
    post('/webauthn/options')
      .then(function (o) {
        var opts = {
          challenge: toBuf(o.challenge),
          rpId: o.rp_id,
          userVerification: o.user_verification,
          timeout: o.timeout,
          allowCredentials: (o.allow || []).map(function (id) {
            return { type: 'public-key', id: toBuf(id) };
          })
        };
        return navigator.credentials.get({ publicKey: opts });
      })
      .then(function (c) {
        var r = c.response;
        return post('/webauthn/assert', {
          id: c.id,
          client_data_json: toB64(r.clientDataJSON),
          authenticator_data: toB64(r.authenticatorData),
          signature: toB64(r.signature),
          user_handle: r.userHandle ? toB64(r.userHandle) : null
        });
      })
      .then(function (j) {
        window.location.assign(j.redirect);
      })
      .catch(function (e) {
        btn.disabled = false;
        show(e && e.message ? e.message : (err && err.dataset.notAccepted) || '');
      });
  });
})();
