// Kiko, the Kikya companion: a small fluffy creature drawn and animated here.
window.Kiko = (function(){
  var CSS = '.kiko{display:block;cursor:pointer;line-height:0;user-select:none}'
  + '.kiko svg{width:100%;height:100%;overflow:visible}'
  + '.kiko g,.kiko ellipse,.kiko path,.kiko circle{transform-box:fill-box;transform-origin:50% 100%;transition:transform .25s,opacity .25s}'
  + '.kiko .body{animation:kk-breathe 3s ease-in-out infinite}'
  + '.kiko .lid{transform-origin:50% 0;transform:scaleY(0);animation:kk-blink 4.5s infinite}'
  + '.kiko .zzz,.kiko .dots,.kiko .mouth-open,.kiko .mouth-o,.kiko .mouth-sad{opacity:0}'
  + '.kiko.walk .footl{animation:kk-step .5s infinite}.kiko.walk .footr{animation:kk-step .5s -.25s infinite}'
  + '.kiko.walk .body{animation:kk-bob .5s infinite}'
  + '.kiko.run .footl{animation:kk-step .22s infinite}.kiko.run .footr{animation:kk-step .22s -.11s infinite}'
  + '.kiko.run .body{animation:kk-bob .22s infinite}.kiko.run .all{transform:rotate(7deg)}'
  + '.kiko.sit .body{transform:translateY(5px) scale(1.05,.92)}.kiko.sit .footl{transform:translate(-4px,1px)}.kiko.sit .footr{transform:translate(4px,1px)}'
  + '.kiko.sleep .body{transform-origin:50% 100%;animation:kk-snore 3.6s ease-in-out infinite}'
  + '.kiko.sleep .lid,.kiko.offline .lid{animation:none;transform:scaleY(1)}.kiko.offline .lid{transform:scaleY(.55)}'
  + '.kiko.sleep .zzz{opacity:1;animation:kk-zzz 2.4s infinite}'
  + '.kiko.think .pupil{transform:translate(3px,-4px)}.kiko.think .dots{opacity:1;animation:kk-zzz 1.6s infinite}'
  + '.kiko.talk .mouth,.kiko.happy .mouth{opacity:0}.kiko.talk .mouth-open{opacity:1;animation:kk-talk .28s infinite alternate}'
  + '.kiko.happy .all{animation:kk-jump .6s ease-out infinite}.kiko.happy .mouth-open{opacity:1}'
  + '.kiko.surprised .mouth,.kiko.confused .mouth{opacity:0}.kiko.surprised .mouth-o{opacity:1}'
  + '.kiko.surprised .eye{transform:scale(1.18)}.kiko.surprised .all{animation:kk-jump .35s ease-out 1}'
  + '.kiko.confused .all{transform:rotate(-14deg)}.kiko.confused .mouth-sad{opacity:1}'
  + '.kiko.offline .mouth{opacity:0}.kiko.offline .mouth-sad{opacity:1}.kiko.offline .all{filter:saturate(.45)}.kiko.offline .ear{transform:translateY(6px)}'
  + '.kiko.still *{animation:none!important;transition:none!important}'
  + '@keyframes kk-breathe{50%{transform:scale(1.025,.975)}}'
  + '@keyframes kk-blink{0%,93%,100%{transform:scaleY(0)}96%{transform:scaleY(1)}}'
  + '@keyframes kk-step{0%,100%{transform:translate(0,0)}25%{transform:translate(4px,-6px)}50%{transform:translate(7px,0)}}'
  + '@keyframes kk-bob{50%{transform:translateY(-3px)}}'
  + '@keyframes kk-snore{0%,100%{transform:translateY(5px) scale(1.04,.9)}50%{transform:translateY(5px) scale(1.01,.96)}}'
  + '@keyframes kk-zzz{0%{opacity:0;transform:translate(0,4px)}40%{opacity:1}100%{opacity:0;transform:translate(6px,-8px)}}'
  + '@keyframes kk-talk{from{transform:scaleY(.25)}to{transform:scaleY(1)}}'
  + '@keyframes kk-jump{0%,100%{transform:translateY(0) scale(1.05,.95)}50%{transform:translateY(-12px) scale(.97,1.04)}}';
  var tufts = '';
  for (var i = 0; i < 18; i++) {
    var a = i / 18 * Math.PI * 2;
    tufts += '<circle cx="' + (50 + Math.cos(a) * 31).toFixed(1) + '" cy="' + (53 + Math.sin(a) * 28).toFixed(1) + '" r="7.5"/>';
  }
  var eye = function(x){ return '<g class="eye"><ellipse cx="'+x+'" cy="49" rx="9" ry="10.5" fill="#fff"/>'
    + '<g class="pupil"><circle cx="'+x+'" cy="51" r="6" fill="#24103f"/><circle cx="'+(x+2.4)+'" cy="48.4" r="2.2" fill="#fff"/></g>'
    + '<ellipse class="lid" cx="'+x+'" cy="49" rx="9.6" ry="11" fill="#8b45e6"/></g>'; };
  var SVG = '<svg viewBox="0 0 100 100"><defs><radialGradient id="kkf" cx="38%" cy="30%" r="80%">'
    + '<stop offset="0" stop-color="#c9a6ff"/><stop offset=".55" stop-color="#8b45e6"/><stop offset="1" stop-color="#6420b8"/></radialGradient></defs>'
    + '<g class="all"><ellipse class="footl" cx="36" cy="89" rx="10" ry="6.5" fill="#54189c"/><ellipse class="footr" cx="64" cy="89" rx="10" ry="6.5" fill="#54189c"/>'
    + '<g class="body"><path class="ear" d="M24 36C14 20 17 8 22 9s18 11 20 17z" fill="#8b45e6"/><path class="ear" d="M76 36c10-16 7-28 2-27S60 20 58 26z" fill="#8b45e6"/>'
    + '<g fill="url(#kkf)"><ellipse cx="50" cy="53" rx="33" ry="30"/>' + tufts + '</g>'
    + '<ellipse cx="50" cy="70" rx="17" ry="11" fill="#d8c2ff" opacity=".55"/>'
    + eye(37) + eye(63)
    + '<ellipse cx="25" cy="62" rx="5" ry="3" fill="#ff8ad0" opacity=".55"/><ellipse cx="75" cy="62" rx="5" ry="3" fill="#ff8ad0" opacity=".55"/>'
    + '<path class="mouth" d="M44 63q3 4 6 0q3 4 6 0" fill="none" stroke="#24103f" stroke-width="2.2" stroke-linecap="round"/>'
    + '<path class="mouth-open" d="M43 62q7 2 14 0q-1 10-7 10t-7-10z" fill="#3a0f55"/>'
    + '<circle class="mouth-o" cx="50" cy="66" r="4.5" fill="#3a0f55"/>'
    + '<path class="mouth-sad" d="M44 68q6-6 12 0" fill="none" stroke="#24103f" stroke-width="2.2" stroke-linecap="round"/></g></g>'
    + '<text class="zzz" x="78" y="22" fill="#c9a6ff" font-size="17" font-weight="700">z</text>'
    + '<g class="dots" fill="#c9a6ff"><circle cx="78" cy="22" r="3"/><circle cx="87" cy="16" r="4"/><circle cx="97" cy="9" r="5"/></g></svg>';
  var STATES = ['idle','walk','run','sit','sleep','think','talk','happy','surprised','confused','offline'];

  function create(size){
    if (!document.getElementById('kikoCss')) {
      var s = document.createElement('style'); s.id = 'kikoCss'; s.textContent = CSS; document.head.appendChild(s);
    }
    var el = document.createElement('div');
    el.className = 'kiko idle'; el.style.width = el.style.height = size + 'px';
    el.innerHTML = SVG;
    return el;
  }
  function set(el, state){
    STATES.forEach(function(n){ el.classList.toggle(n, n === state); });
  }
  // Lives along the bottom of `box`: wanders, rests, and never leaves it.
  function live(box, onClick){
    var el = create(34), cfg = {}, mood = '', moodUntil = 0, x = 10, dir = 1, timer = 0, frame = 0, last = 0;
    el.style.position = 'absolute'; el.style.bottom = '0'; el.style.pointerEvents = 'auto'; el.title = 'Kiko';
    box.appendChild(el);
    function place(){ el.style.left = x + 'px'; el.firstChild.style.transform = dir < 0 ? 'scaleX(-1)' : ''; }
    function halt(){ cancelAnimationFrame(frame); clearTimeout(timer); frame = 0; }
    function go(state, speed){
      set(el, state); last = 0;
      var until = Date.now() + 2000 + Math.random() * 4000;
      (function step(t){
        if (last) x += dir * speed * (t - last) / 1000;
        last = t;
        var max = Math.max(0, box.clientWidth - el.offsetWidth);
        if (x >= max) { x = max; dir = -1; } else if (x <= 0) { x = 0; dir = 1; }
        place();
        if (Date.now() < until) frame = requestAnimationFrame(step); else { set(el, 'idle'); rest(); }
      })(performance.now());
    }
    function rest(){
      clearTimeout(timer);
      var pause = { often: 2500, normal: 6000, rare: 15000 }[cfg.frequency] || 6000;
      if (cfg.mode === 'calm') pause *= 1.8; if (cfg.mode === 'active') pause *= .5;
      timer = setTimeout(next, pause * (.6 + Math.random()));
    }
    function next(){
      halt();
      if (document.hidden || cfg.still) { rest(); return; }
      if (mood && (!moodUntil || Date.now() < moodUntil)) { set(el, mood); if (moodUntil) timer = setTimeout(next, moodUntil - Date.now()); return; }
      mood = '';
      var calm = ['idle','sit','sleep','sleep','walk'], active = ['walk','walk','run','happy','idle'],
          random = ['idle','walk','run','sit','sleep','happy','surprised','confused','walk'];
      var list = cfg.mode === 'calm' ? calm : cfg.mode === 'active' ? active : random;
      var pick = list[Math.floor(Math.random() * list.length)];
      if ((pick === 'walk' || pick === 'run') && cfg.walk !== false) {
        if (Math.random() < .4) dir = -dir;
        go(pick, (pick === 'run' ? 2.6 : 1) * (cfg.speed || 30));
      } else {
        set(el, pick === 'walk' || pick === 'run' ? 'idle' : pick);
        if (pick === 'surprised' || pick === 'happy' || pick === 'confused') timer = setTimeout(function(){ set(el, 'idle'); rest(); }, 1600);
        else rest();
      }
    }
    function react(state, ms){ halt(); mood = state; moodUntil = ms ? Date.now() + ms : 0; next(); }
    el.addEventListener('mouseenter', function(){ if (!mood) { halt(); set(el, 'surprised'); timer = setTimeout(function(){ set(el, 'idle'); rest(); }, 1200); } });
    el.addEventListener('click', function(e){ e.stopPropagation(); react('happy', 1500); if (onClick) onClick(); });
    el.addEventListener('pointerdown', function(e){ e.stopPropagation(); });
    var applied = '', seq = -1;
    return {
      el: el, react: react,
      update: function(c){
        var key = JSON.stringify([c.enabled, c.size, c.speed, c.opacity, c.frequency, c.mode, c.walk, c.still, c.side]);
        if (key !== applied) {
          applied = key; cfg = c; halt();
          el.style.display = c.enabled ? 'block' : 'none';
          el.style.width = el.style.height = (c.size || 34) + 'px';
          el.style.opacity = (c.opacity || 100) / 100;
          el.classList.toggle('still', !!c.still);
          x = c.side === 'left' ? 0 : c.side === 'right' ? Math.max(0, box.clientWidth - (c.size || 34)) : x;
          place(); set(el, 'idle'); if (c.enabled) rest();
        }
        if (c.seq !== seq) {
          seq = c.seq;
          if (c.mood) react(c.mood, c.mood === 'happy' || c.mood === 'confused' ? 3000 : 0);
          else if (mood) react('idle', 1);
        }
      }
    };
  }
  return { create: create, set: set, live: live, states: STATES };
})();
