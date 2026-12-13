const fs = require('node:fs'), path = require('node:path'), http = require('node:http'), assert = require('node:assert/strict'), {spawn} = require('node:child_process');
// Node 22+ and locally installed Chromium. All IPC is mocked in the browser.
// Run with node tools/battle-ui-smoke.cjs. Set CHROME_BIN to select a local executable.
// Optional preview: SUGAR_BATTLE_CORPUS plus SUGAR_PREVIEW_LOG pointing at the
// --nocapture output of battle_preview::tests (including the portable OCR replay).
const ui = path.resolve(__dirname, '../apps/sugar-desktop/ui');
const out = path.resolve(__dirname, '../artifacts/battle');
fs.mkdirSync(out,{recursive:true});
const executable = [
  process.env.CHROME_BIN,
  ...[process.env.ProgramFiles, process.env['ProgramFiles(x86)'],process.env.LOCALAPPDATA].filter(Boolean).flatMap(base=>[
    path.join(base,'Google/Chrome/Application/chrome.exe'),
    path.join(base,'Microsoft/Edge/Application/msedge.exe'),
  ]),
].find(filename=>filename && fs.existsSync(filename));
if (!executable) throw new Error('Set CHROME_BIN to the local Chrome or Edge binary');
const temp = path.join(require("node:os").tmpdir(), 'sugar-battle-ui-smoke');
const mock = '('+function() {
  window.requests=[];
  window.commands=[];
  window.trials=[];
  window.sequences=[];
  window.snap=null;
  window.__TAURI__ = {event:{listen:async(name,handler)=>{if(name==='sugar://runtime-event')window.runtimeEvent=handler;return ()=>{};}},core:{invoke:async (command,args) => {
    window.commands.push(command);
    if (command === 'settings_boot') {
      const form=await fetch('/entry.json').then(r=>r.json());
      if(location.search.includes('compact')){
        Object.assign(form.runOptions,{shopRefreshLimit:false,shopRefreshMinimum:370,shopRemovalLimit:true,shopRemovalMinimum:145,safeMeditation:false});
        Object.assign(form.seasonOptions,{desireCards:[],desireTypes:[]});
      }
      return form;
    }
    if (command==='settings_action' && args.action==='read_run_controls') {
      return {controls:{debug:false,debugRecovery:false,cadence:1,delay:0},delayOptions:['默认']};
    }
    if (command === 'settings_action' && args.action === 'save_script') { window.lastScript = args.payload; return {}; }
    if(command==='battle_replay'){
      const {images,readNames,priority,target}=args;
      window.sequences.push({readNames,priority,target,times:images.map(f=>f.atMs),sizes:images.map(f=>f.image.length)});
      if (window.sequenceError) throw new Error(window.sequenceError);
      if (window.holdSequence) await new Promise(resolve=>window.releaseSequence=resolve);
      const frames=structuredClone(priority==="tactical" && window.tacticalFrames || window.sequenceFrames);
      if (!readNames) for (const report of frames) for (const card of report.hand) card.name=card.catalogOwner=card.targetScope=null;
      return {frames};
    }
    if(command==='battle_preview'){
      const {priority,target,image,readNames}=args;
      window.trials.push({priority,target,readNames,length:image.length,png:image.startsWith('iVBOR')});
      if (window.previewError) throw new Error(window.previewError);
      if (window.holdPreview) await new Promise(resolve=>window.releasePreview=resolve);
      const result=structuredClone(window.reports[priority] ?? window.reports.balanced);
      for (const card of result.hand) {
        if (!readNames) { card.name=card.catalogOwner=card.targetScope=null; }
        else if (window.nameFaults && card.slot === 3) card.name=null;
        else if (window.nameFaults && card.slot === 4) card.name='很长的卡牌名称不应挤掉费用';
      }
      return result;
    }
    if(command==='settings_action' && args.action==='preview_plan')return {plan:{chapter:"零式",map:"幻象剧场",actor:"中间",focus:"优先寻找目标装备",next:"先找缺少的装备",reason:"",upgrades:[]},goals:[],quotas:{}};
    if(command==='desktop_preferences') return {preferences:{watchdog:'restart_round',complete_rounds:0},acceptance_read_only:location.search.includes('ro'),ocr:{state:'ready'}};
    if(command==='runtime_list_instances') return [{id:1,name:'离线测试 · 长名称实例 · 观察顶栏宽度',running:true,adbPort:12345}];
    if(command==='runtime_snapshot') return window.snap;
    if(command==='runtime_disconnect'){window.snap=null;return null;}
    if(command==='runtime_connect') return window.snap={mode:args.request.mode,state:'idle',pageName:'战斗',frameMs:31.5,deviceLabel:'离线测试 · 长名称实例 · 观察顶栏宽度',decision:{waiting:true},goals:[{label:'环绕之光',acquired:1,remaining:1,total:2}]};
    if(command==='runtime_control'){
      const {action,battle} = args.request;
      window.requests.push(args.request);
      if(window.holdControl) await new Promise(resolve=>window.releaseControl=resolve);
      window.snap.state=({start:'running',pause:'paused',resume:'running',stop:'idle'})[action];
      window.snap.pause=action==='pause'?'已手动暂停':null;
      if(action==='start') window.snap.battle={config:battle,phase:'playing',
        decision:'选择第 3 张攻击牌',reason:'行动点充足，左侧敌人已确认，当前手牌可用。',
        cardsPlayed:7, battles:3, turns:1, elapsedMs:162123, sorties:2, wins:1, ap:3, handCount:6,
        auto:battle.priority==='tactical'?null:false, manualLock:battle.priority==='tactical', rejectedInputs:0,
        enemyCounts:[2,null,0,10],ep:5,egoReady:[1,3],
        teamVitals:{hp:3504,maxHp:3504,hpPercent:100,shield:77,statusIcons:4},
        enemyVitals:[
          {hp:300,hpPercent:31,shield:null,statusIcons:2,tenacityPercent:35},
          {hp:null,hpPercent:null,shield:0,statusIcons:null,tenacityPercent:null},
          {hp:993,hpPercent:80,shield:0,statusIcons:null,tenacityPercent:100},
          {hp:787,hpPercent:55,shield:230,statusIcons:3,tenacityPercent:70},
        ],
        hand:Array.from({length:6},(_,i)=>({slot:i+1,cost:i===4?null:i%3,
          tactic:battle.priority==='tactical'?['','治愈并回复行动点','全体攻击','','',''][i]:'',
          ...(battle.priority==='tactical' ? [
            {name:'剑光', ownerMarker:[271,515], catalogOwner:'海德玛丽', portraitOwner:'海德玛丽'},
            {name:'水之源', catalogOwner:'米卡'},
            {name:'测试牌', ownerMarker:[480,501], catalogOwner:'牌表角色', portraitOwner:'头像角色'},
            {name:'超长名称的第四张手牌', ownerMarker:[650,501]},
            {catalogOwner:'未核实', portraitOwner:'未核实', ownerMarker:[-1,100]},
            {ownerMarker:[861,500]},
          ][i] : {}),
          kind:['攻击','技能','攻击','能力','未知','攻击'][i],selected:i===2}))};
      if(action==='stop')delete window.snap.battle;
      return window.snap;
    }
    throw new Error('unexpected call '+command);
  }}};
}.toString()+')();';
const types={'.js':'text/javascript','.html':'text/html','.css':'text/css','.png':'image/png'};
const server=http.createServer((req,res)=>{
  const key = req.url.split('?')[0].slice(1)||'index.html';
  if (key === 'entry.json') {
    res.writeHead(200, {'Content-type':'application/json'});
    res.end(fs.readFileSync(path.join(process.env.SUGAR_DASHBOARD_FIXTURE || 'target/dashboard-fixture', 'entry-ui.json')));
    return;
  }
  const ext=path.extname(key);
  if(!/^[a-z0-9.-]+$/.test(key)||!types[ext]||!fs.existsSync(path.join(ui,key))){res.writeHead(404);res.end();return;}
  let bytes=fs.readFileSync(path.join(ui,key));
  if (key==='index.html') bytes=bytes.toString().replace('</head>','<script>'+mock+'</script></head>');
  res.writeHead(200, {'Content-type':types[ext]});
  res.end(bytes);
});
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
async function checkCardSources(evaluate, hand) {
  const shown=await evaluate('Array.from(document.querySelectorAll("#trial-hand li"),row=>({labels:Array.from(row.querySelectorAll(".card-attribution"),el=>el.textContent),title:row.title}))');
  assert.equal(shown.length,hand.length);
  const pins=[];
  hand.forEach((card,i)=>{
    const pin=card.ownerMarker;
    const portrait=pin && card.portraitOwner;
    const owner=card.name && card.catalogOwner;
    const labels=[];
    if (portrait) labels.push("头像 · "+portrait);
    if (owner && owner!==portrait) labels.push("牌表归属 · "+owner);
    if (pin && !labels.length) labels.push("有角色标记");
    assert.deepEqual(shown[i].labels,labels,"card "+card.slot+" names only verified evidence");
    if (owner) assert.ok(shown[i].title.includes("牌表归属 · "+owner));
    if (pin) pins.push(pin);
  });
  const pinInk=await evaluate('('+function(markers) {
    const canvas=document.querySelector("#trial-canvas"), pen=canvas.getContext("2d");
    return markers.map(([x,y])=>{
      const rgba=pen.getImageData(x-30,y-30,60,60).data;
      let dots=0;
      for (let i=0;i<rgba.length;i+=4) if (rgba[i]===195 && rgba[i+1]===236 && rgba[i+2]===255) dots++;
      return dots;
    });
  }.toString()+')('+JSON.stringify(pins)+')');
  assert.ok(pinInk.every(n=>n>10),"missing physical portrait pins "+pinInk);
  assert.equal(await evaluate('document.querySelector("#trial-canvas").getAttribute("aria-label").includes("角色标记")'),pins.length>0);
}
async function checkSeries({frames,tacticalFrames,click,by,val,send,evaluate,hidden,text,viewport,draw,open,close,checkMarkers,root,file}) {
  const home=path.resolve(root,'exports/截图分类/语言待核/入口与法典/游戏主页/入口与法典_游戏主页_home-verified-before-entry_8edee3c180.png');
  const five=path.resolve(root,'checks/evidence/20261122-s5-reliable-completion/国服/1795400467-58de1bfe/操作后/004692-003935.png');
  const browserBatch = (names,sources) => {
    const dt=new DataTransfer(), files=document.querySelector("#smoke-pictures").files;
    for(let i=names.length-1;i>=0;i--)dt.items.add(new File([files[sources[i]??0]],names[i],{type:"image/png"}));
    const picker=document.querySelector("#trial-file");
    picker.files=dt.files;
    picker.dispatchEvent(new Event("change"));
  };
  const upload = async (names,sources=[])=>evaluate('('+browserBatch.toString()+')('+JSON.stringify(names)+','+JSON.stringify(sources)+');true');
  const onFrame = n => until(()=>evaluate('document.querySelector("#battle-preview").getAttribute("aria-busy")==="false" && document.querySelector("#trial-track button[aria-current=step]")?.textContent==="'+n+'"'),'frame '+n);
  const select = async n => { await click('#trial-track button:nth-child('+n+')');await onFrame(n); };
  const fits = async () => assert.deepEqual(await evaluate('(()=>{const d='+by('battle-preview')+';return [d.scrollWidth-d.clientWidth,d.scrollHeight-d.clientHeight]})()'),[0,0],"sequence layout");
  assert.equal(await evaluate(by("trial-file")+".multiple"),true);
  await evaluate('window.holdPreview=false;window.sequenceFrames='+JSON.stringify(frames)+';const input=document.createElement("input");input.type="file";input.id="smoke-pictures";input.multiple=true;input.hidden=true;document.body.append(input);true');
  const {root:doc} = await send("DOM.getDocument");
  const {nodeId} = await send('DOM.querySelector',{nodeId:doc.nodeId,selector:'#smoke-pictures'});
  await send('DOM.setFileInputFiles',{nodeId,files:[file,home,five]});
  await upload(Array.from({length:17},(_,i)=>i+'.png'));
  assert.match(await text('trial-reason'),/16 张/);
  const timestamp=ms=>'frame-'+(1796885212000+ms)+'-0.png';
  await upload([timestamp(0),timestamp(0)]);
  assert.match(await text('trial-reason'),/时间相同/);
  assert.equal(await evaluate('window.sequences.length'),0);
  const names=frames.map(f=>timestamp(f.atMs));
  await upload(names,[0,0,0,0,0,0,1,0,2]);
  await onFrame(1);
  assert.equal(await text("trial-clock"),"按截图时间");
  assert.equal(await text("trial-filename"),names[0]);
  const lengths=[file,home,five].map(f=>fs.readFileSync(f).toString("base64").length);
  assert.deepEqual(await evaluate('window.sequences[0]'),{readNames:true,priority:'balanced',target:'center',
    times:frames.map(f=>f.atMs),sizes:[0,0,0,0,0,0,1,0,2].map(i=>lengths[i])});
  assert.equal(await evaluate(by('trial-previous')+'.disabled'),true);
  assert.match(await text('trial-verdict'),/核对战斗页面/);
  await checkMarkers(frames[0].move,false,false);
  await click('#trial-next');
  await onFrame(2);
  await evaluate('document.querySelector("#trial-next").dispatchEvent(new KeyboardEvent("keydown",{key:"ArrowRight",bubbles:true}));true');
  await onFrame(3);
  assert.match(await text("trial-verdict"),/模拟操作.*关闭游戏自律/);
  assert.match(await text("trial-hand"),/水之源.*剑光/);
  await checkMarkers(frames[2].move,false,false);
  await checkCardSources(evaluate,frames[2].hand);
  await viewport(1060,740);
  await fits();
  await draw('preview-sequence-1060');
  await select(6);
  assert.match(await text('trial-feedback'),/不重复切换/);
  assert.equal(await text('trial-source'),'回看第 3 帧');
  await viewport(800,600);
  await fits();
  await draw('preview-feedback-800');
  await click('#trial-source');
  await onFrame(3);
  await select(7);
  assert.match(await text('trial-verdict'),/中断/);
  assert.equal(await text('trial-hand'),'');
  assert.equal(await hidden('trial-source'),true);
  assert.equal(await hidden('trial-vitals'),true,'non-battle screen clears health');
  await checkCardSources(evaluate,[]);
  await select(8);
  assert.match(await text('trial-feedback'),/中间画面不完整/);
  await select(9);
  assert.match(await text('trial-feedback'),/900 毫秒/);
  assert.equal(frames[8].enemyCounts.length,5);
  assert.match(await text('trial-facts'),/已定位 5 敌/);
  await checkCardSources(evaluate,frames[8].hand);
  assert.ok((await text("trial-facts")).includes("敌方行动倒数 "+frames[8].enemyCounts.map(n=>n??"—").join(" / ")));
  assert.equal(await evaluate(by('trial-next')+'.disabled'),true);
  await fits();
  await draw("preview-five-800");
  assert.equal(await evaluate('window.sequences.length'),1,'frame navigation should reuse report');
  await select(6);
  await val('#trial-target','urgent');
  await onFrame(6);
  assert.equal(await evaluate('window.sequences.at(-1).readNames'),false);
  await checkCardSources(evaluate,frames[5].hand);
  assert.match(await text('trial-hand'),/水之源.*剑光/);
  await val('#trial-target','center');
  await onFrame(6);
  assert.equal(await evaluate('window.sequences.length'),2,'revisiting same sequence tactics must use cache');
  if (tacticalFrames) {
    await evaluate('window.tacticalFrames='+JSON.stringify(tacticalFrames)+';true');
    await val('#trial-priority','tactical');
    await onFrame(6);
    assert.equal(await evaluate('window.sequences.at(-1).readNames'),true);
    assert.ok((await text('trial-vitals')).includes("生命 3504 / 3504"));
    await select(9);
    assert.ok((await text('trial-vitals')).includes("生命 2004 / 2641"));
    assert.equal(await evaluate('document.querySelectorAll("#trial-vitals button").length'),6);
    await click("#trial-vitals button:nth-child(6)");
    const enemy=tacticalFrames[8].enemyVitals[4];
    const expected="生命 "+(enemy.hp??"—")+" · 护盾 "+(enemy.shield??"—")+" · 韧性 "+
      (enemy.tenacityPercent==null?"—":enemy.tenacityPercent+"%")+" · 状态图标 "+(enemy.statusIcons??"—");
    assert.equal(await evaluate('document.querySelector("#trial-vitals p").textContent'),expected);
    await fits();
    await draw("preview-enemies-800");
    await viewport(1060,740);
    await fits();
    await draw("preview-enemies-1060");
    await viewport(800,600);
    await val('#trial-priority','balanced');
    await onFrame(9);
  }

  // Synthetic stress fixture combines upper bounds, including ten cards,
  // five enemy counts, three lit skills and the longest target scope.
  await evaluate('window.sequenceFrames=Array.from({length:16},(_,i)=>({...window.sequenceFrames[0],atMs:i*300,enemyCount:5,enemyCounts:[10,11,null,22,33],ep:6,skills:[1,2,3],handCount:10,hand:Array.from({length:10},(_,j)=>({slot:j+1,name:"手牌",kind:"技能",cost:0,targetScope:"指定敌人并溅射",catalogOwner:"牌表角色",portraitOwner:"头像角色",ownerMarker:[220+j*72,480]})),trace:{kind:"play",title:"第 2 张 · 技能",reason:"假定拖牌已送达，等待后续画面核实离手。",slot:2}}));true');
  const untimed=Array.from({length:16},(_,i)=>'第'+(i+1)+'张.png');
  await upload(untimed);
  await onFrame(1);
  await checkMarkers(frames[0].move,true);
  assert.match(await text('trial-clock'),/文件名.*300/);
  assert.deepEqual(await evaluate('window.sequences.at(-1).times'),untimed.map((_,i)=>i*300));
  await select(12);
  assert.equal(await text('trial-filename'),'第12张.png');
  assert.equal(await evaluate('document.querySelectorAll("#trial-hand .card-attribution").length'),20,'conflicting evidence retains both sources in long hands');
  assert.match(await evaluate('document.querySelector("#trial-hand .trial-selected").title'),/头像 · 头像角色.*牌表归属 · 牌表角色.*来源不同/);
  assert.ok(await evaluate('document.querySelector("#trial-hand").clientHeight >= 70'),'visible hand rows');
  await fits();
  await evaluate('window.sequenceError="第 2 张无法加载。截图文件已损坏";true');
  await upload(untimed.slice(0,2));
  await until(()=>evaluate('document.querySelector("#trial-reason").textContent.includes("第 2 张无法加载")'),'batch error');
  assert.equal(await text('trial-hand'),'');
  assert.equal(await hidden('trial-canvas'),true);
  await evaluate('window.sequenceError=null;window.holdSequence=true;true');
  await upload(untimed.slice(0,2));
  await until(()=>evaluate('typeof window.releaseSequence==="function"'),'pending sequence IPC');
  await close();
  await open();
  await evaluate('window.releaseSequence();true');
  await sleep(60);
  assert.equal(await hidden('trial-canvas'),true);
  assert.equal(await text('trial-track'),'');
  await evaluate('document.querySelector("#smoke-pictures").remove();true');
}

async function checkPreview({ click, by, val, send, evaluate, hidden, text, viewport, draw }) {
  const noRuntime = async () => {
    assert.deepEqual(await evaluate('window.commands.filter(cmd=>cmd.startsWith("runtime_"))'), []);
  };
  const open = async () => {
    await click('#battle-preview-open');
    assert.equal(await evaluate(by('battle-preview')+'.open'), true);
    assert.equal(await hidden('trial-canvas'), true);
    assert.equal(await hidden('trial-empty'), false);
  };
  const close = async () => {
    await click('#trial-close');
    await until(()=>evaluate('!document.querySelector("#battle-preview").open && document.querySelector("#trial-canvas").hidden'), 'close preview');
    assert.equal(await text('trial-hand'), '');
    assert.equal(await text('trial-scope'), '');
    assert.equal(await hidden('trial-scope'),true);
  };
  const badFile = async (type,length) => {
    await evaluate('(()=>{ const input='+by('trial-file')+'; const transfer=new DataTransfer(); transfer.items.add(new File([new Uint8Array('+length+')],"invalid",{type:'+JSON.stringify(type)+'}));input.files=transfer.files;input.dispatchEvent(new Event("change"));})()');
    assert.match(await text('trial-reason'), /6 MB.*PNG.*WebP/);
    assert.equal(await hidden('trial-canvas'),true);
  };
  await evaluate('window.commands=[];true');
  await open();
  await draw('preview-empty-1060');
  await badFile('image/jpeg', 100);
  await badFile('image/png', 6*1024*1024+1);
  assert.deepEqual(await evaluate('window.trials'), []);
  await close();
  await noRuntime();

  const root = process.env.SUGAR_BATTLE_CORPUS;
  const log = process.env.SUGAR_PREVIEW_LOG;
  if (!root || !log) {
    console.log('Original preview skipped. Set SUGAR_BATTLE_CORPUS and SUGAR_PREVIEW_LOG to load both Rust reports.');
    return;
  }
  const file = path.resolve(root,'assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png');
  const length = fs.readFileSync(file).toString('base64').length;
  const reports=fs.readFileSync(log,'utf8').split(/\r?\n/).map(line=>line.replace(/^test .*? \.\.\. (?=\{)/,'')).filter(line=>line.startsWith('{')).map(line=>JSON.parse(line));
  const balanced = reports.find(item => item.move?.slot === 2 && item.hand?.[1]?.name);
  const anonymous = reports.find(item => item.move?.slot === 2 && !item.hand?.[1]?.name);
  const attack = reports.find(item => item.move?.slot === 5);
  const tactical = reports.find(item => item.tactical)?.tactical;
  assert.equal(balanced?.hand[1].name, '水之源', 'missing OCR report of second card');
  assert.equal(balanced?.hand[4].name, '剑光', 'missing OCR report of fifth card');
  assert.equal(balanced.hand.filter(card => card.name).length,5);
  assert.ok(anonymous && attack,'missing no-OCR reports');
  assert.deepEqual(balanced.move, anonymous.move, 'recognition may label the hand but must not change the move');
  if (balanced.hand.some(card => card.targetScope)) {
    assert.equal(balanced.hand[1].targetScope,'无需指定目标');
    assert.equal(balanced.hand[4].targetScope,'指定敌人');
  } else console.log('No optional target index in this Rust report. Checking hidden state.');
  await evaluate('window.reports='+JSON.stringify({balanced,attack,tactical})+';true');
  const upload = async (source = file) => {
    const {root} = await send('DOM.getDocument');
    const {nodeId} = await send('DOM.querySelector',{nodeId:root.nodeId,selector:'#trial-file'});
    await send('DOM.setFileInputFiles',{nodeId,files:[source]});
  };
  const checkMarkers = async (move, showArrow, showCard = true) => {
    const [x,y]=move.from, [tx,ty]=move.to;
    for (const [cx,cy,expected] of [[x-25,y,showCard],[tx,ty,showArrow],
      [Math.round((x+tx)/2), Math.round((y+ty)/2),showArrow]]) {
      const color=await evaluate('Array.from('+by('trial-canvas')+'.getContext("2d").getImageData('+cx+','+cy+',1,1).data)');
      const marker=[230,255,179,255];
      if (expected) assert.deepEqual(color,marker,'missing marker at '+[cx,cy]);
      else assert.notDeepEqual(color,marker,'unexpected marker at '+[cx,cy]);
    }
  };
  const verify = async (report,name) => {
    await until(()=>evaluate('document.querySelector("#trial-choice").textContent === '+JSON.stringify(report.title)+' && !document.querySelector("#trial-priority").disabled'),name);
    assert.match(await text('trial-facts'),/行动点 3.*手牌 5.*已定位 1 敌.*自律已开/);
    if (report.enemyCounts?.length) {
      assert.ok((await text('trial-facts')).includes('敌方行动倒数 '+(report.enemyCounts[0]??'—')));
    }
    if (report.teamVitals?.hpPercent != null) {
      assert.equal(await evaluate('document.querySelector("#trial-vitals button strong").textContent'),report.teamVitals.hpPercent+"%");
      assert.equal(await evaluate('document.querySelectorAll("#trial-vitals button").length'),report.enemyCount+1);
    } else if (report.hp != null) assert.ok((await text("trial-facts")).includes("我方生命约 "+report.hp+"%"));
    assert.equal(await evaluate('document.querySelectorAll("#trial-hand li").length'),5);
    const labels = await evaluate('Array.from(document.querySelectorAll("#trial-hand li span:nth-child(2)"),el=>el.textContent)');
    assert.deepEqual(labels, balanced.hand.map(card => card.name || card.kind), 'readable names survive strategy changes');
    const scopes = balanced.hand.map(card => card.targetScope || '');
    const tooltips = await evaluate('Array.from(document.querySelectorAll("#trial-hand li"),el=>el.title)');
    await checkCardSources(evaluate,balanced.hand);
    scopes.forEach((scope,i)=>{ if (scope) assert.ok(tooltips[i].endsWith(scope), tooltips[i]); });
    const scope = scopes[report.move.slot - 1];
    assert.equal(await text("trial-scope"), scope, 'selected card target belongs to its slot');
    assert.equal(await hidden("trial-scope"), !scope);
    const reason = await text("trial-reason");
    if (!scope) assert.match(reason,/没看清目标范围/);
    else if (scope==="指定敌人") assert.match(reason,/左起第 1 个敌人/);
    else {
      assert.match(reason,/拖入战场/);
      assert.doesNotMatch(reason,/左起|第 1 个敌人|是否需要指定目标/);
    }
    if (report.move.count != null) assert.match(reason,/本手可打 5 张，共 3 点/);
    const slot=await evaluate('document.querySelector("#trial-hand li.trial-selected").textContent');
    assert.ok(slot.startsWith('#'+report.move.slot+' '),slot);
    const metrics=await evaluate('(()=>{const d='+by('battle-preview')+',c='+by('trial-canvas')+',b=c.getBoundingClientRect(),r=d.getBoundingClientRect();return [d.scrollWidth-d.clientWidth,d.scrollHeight-d.clientHeight,r.top,r.bottom-innerHeight,c.width,c.height,Math.abs(b.width/b.height-c.width/c.height)]})()');
    assert.ok(metrics[0]===0 && metrics[1]===0 && metrics[2]>=0 && metrics[3]<=0, 'modal overflow '+metrics);
    assert.deepEqual(metrics.slice(4,6),[report.width,report.height]);
    assert.ok(metrics[6]<.01,'distorted canvas '+metrics);
    await checkMarkers(report.move,scope==="指定敌人");
    await draw(name);
  };
  await open();
  await upload();
  await verify(balanced,'preview-balanced-1060');
  await viewport(800,600);
  await verify(balanced,'preview-balanced-800');
  await val('#trial-priority','attack');
  await verify(attack,'preview-attack-800');
  assert.match(await evaluate('document.querySelector(".trial-selected").title'),/剑光.*攻击.*1 费/);
  await val('#trial-target','right');
  await until(()=>evaluate('window.trials.length===3 && !document.querySelector("#trial-target").disabled'),'target update');
  await val('#trial-target','center');
  assert.deepEqual(await evaluate('window.trials'),[
    {priority:'balanced',target:'center',readNames:true,length,png:true},
    {priority:'attack',target:'center',readNames:false,length,png:true},
    {priority:'attack',target:'right',readNames:false,length,png:true},
  ],'switching back should reuse the same photo and selected preferences');
  await val('#trial-priority','tactical');
  await verify(tactical ?? balanced,'preview-tactical-800');
  assert.equal(await evaluate("window.trials.at(-1).readNames"),true,'tactics require the real OCR path even after switching preferences');
  assert.match(await evaluate(by('trial-priority')+'.title'),/牌名.*均衡/);
  assert.equal(await hidden('trial-kicker'),false);
  if (tactical?.move?.tacticReason) assert.ok((await text('trial-reason')).includes(tactical.move.tacticReason));
  const tags=(tactical?.hand ?? []).filter(card => card.tactic);
  if (!tags.length) assert.match(await text('trial-kicker'),/均衡/);
  for (const {slot,tactic} of tags) {
    const title=await evaluate('document.querySelector("#trial-hand li:nth-child('+slot+')").title');
    assert.ok(title.includes(tactic),title);
  }
  await val('#trial-priority','attack');
  assert.equal(await hidden('trial-kicker'),true,'earlier tactical reasoning must clear on strategy switch');
  // Synthetic readings supplement the two real single-enemy reports. Zero is
  // an immediate threat and a missing countdown must stay visibly unknown.
  await evaluate('window.reports.skill={...window.reports.balanced,ep:5,hp:100,teamVitals:null,enemyVitals:[],skills:[1,2,3],enemyCount:4,enemyCounts:[2,null,0,10],handCount:10,hand:Array.from({length:10},(_,i)=>({slot:i+1,cost:i,kind:"技能"}))};true');
  await val('#trial-target','urgent');
  await val('#trial-priority','skill');
  await until(()=>evaluate('document.querySelector("#trial-facts").textContent.includes("EGO")'),'skill report');
  assert.match(await text('trial-facts'), /敌方行动倒数.*2 \/ — \/ 0 \/ 10.*EP 5.*EGO 1、2、3 亮起.*我方生命约 100%/);
  assert.equal(await evaluate("window.trials.at(-1).target"),"urgent");
  assert.equal(await evaluate('document.querySelector("#battle-preview").scrollHeight-document.querySelector("#battle-preview").clientHeight'),0,'ten-card preview overflows');
  // Inject one unreadable and one overlong slot into the real five-card report.
  await val('#trial-priority','balanced');
  await evaluate('window.nameFaults=true;true');
  await upload();
  await until(()=>evaluate('document.querySelector("#trial-hand").textContent.includes("#3 技能")'),'unreadable third title');
  assert.equal(await evaluate('window.trials.at(-1).readNames'),true);
  assert.match(await text('trial-hand'), /#1 水之伞 1 费.*#2 水之源 0 费.*#3 技能 0 费.*#5 剑光 1 费/);
  assert.doesNotMatch(await evaluate('document.querySelector("#trial-hand li:nth-child(3)").title'), /无需指定目标/);
  assert.doesNotMatch(await evaluate('document.querySelector("#trial-hand li:nth-child(3)").title'), /牌表归属/);
  assert.equal(await evaluate('document.querySelector("#trial-hand").scrollWidth-document.querySelector("#trial-hand").clientWidth'),0,'long name clips inside slot');
  await val('#trial-priority','attack');
  assert.equal(await evaluate('window.trials.at(-1).readNames'),false);
  assert.match(await evaluate('document.querySelector(".trial-selected").title'),/剑光.*攻击.*1 费/);
  await val('#trial-target','left');
  assert.equal(await evaluate('window.trials.at(-1).readNames'),false);
  assert.match(await text('trial-hand'), /水之伞.*水之源.*剑光/);
  await evaluate('window.nameFaults=false;window.reports.balanced='+JSON.stringify(anonymous)+';true');
  await val('#trial-priority','balanced');
  await upload();
  await until(()=>evaluate('document.querySelector("#trial-hand").textContent.includes("#2 技能")'),'empty OCR fallback');
  assert.equal(await evaluate('window.trials.at(-1).readNames'),true);
  assert.doesNotMatch(await text('trial-hand'),/水之源|剑光/);
  await checkCardSources(evaluate,anonymous.hand);
  assert.equal(await hidden('trial-scope'),true, 'identity cannot survive replacing picture');
  assert.equal(await text('trial-scope'), '');
  assert.match(await text('trial-reason'),/没看清目标范围/);
  await checkMarkers(anonymous.move,false);
  // The planner always yields a potential drag destination. Only the resolved
  // card type can establish that this should be shown as a directed arrow.
  const scenario = async (scope,move,reason,showArrow,showCard=true) => {
    const input=structuredClone(balanced);
    input.hand[1].targetScope=scope;
    input.move=move && {...input.move,count:5,budget:3,...move};
    if (!move) input.reason='请等遮挡消失后再试。';
    const prior=await evaluate('window.trials.length');
    await evaluate('window.reports.balanced='+JSON.stringify(input)+';true');
    await upload();
    await until(()=>evaluate('window.trials.length>'+prior+' && !document.querySelector("#trial-canvas").hidden'), 'preview scope '+scope);
    const detail=await text('trial-reason');
    assert.match(detail,reason);
    if (showCard) assert.match(detail,/本手可打 5 张，共 3 点/);
    if (!showArrow) assert.doesNotMatch(detail,/左起第|是否需要指定目标/);
    await checkMarkers(balanced.move,showArrow,showCard);
  };
  await scenario('全体敌人',{}, /拖入战场.*全体敌人/,false);
  await scenario('自动选敌',{}, /拖入战场.*自动选敌/,false);
  await scenario('指定敌人并溅射',{}, /左起第 1 个敌人.*溅射/,true);
  await scenario('指定敌人',{enemy:2}, /没看清敌人的位置/,false);
  await scenario('指定敌人',{to:[-1,0]}, /没看清敌人的位置/,false);
  await scenario('指定敌人',{from:null}, /没看清手牌/,false,false);
  await scenario(null,{}, /没看清目标范围/,false);
  await scenario(null,null, /请等遮挡消失后再试/,false,false);
  const shield = reports.find(item => item.shield)?.shield;
  if (shield) {
    await val("#trial-priority","tactical");
    await until(()=>evaluate('!document.querySelector("#trial-priority").disabled'), "switch to tactical");
    await evaluate("window.reports.tactical="+JSON.stringify(shield)+";true");
    await upload(path.resolve(root,"checks/evidence/20261202-v3-056-s5-direct-removal/foreground-cn-1796618086336-material.png"));
    await until(()=>evaluate('document.querySelector("#trial-vitals").textContent.includes("生命 1738 / 1738 · 护盾 77")'), "shield evidence");
    assert.equal(await text("trial-choice"),shield.title);
    assert.ok((await text("trial-facts")).includes("已定位 "+shield.enemyCount+" 敌"));
    await draw("preview-shield-800");
  }
  await evaluate('window.previewError="未看到完整战斗界面，请选择我方回合的手牌原图";true');
  await upload();
  await until(()=>evaluate('document.querySelector("#trial-reason").textContent===window.previewError'),'failed preview');
  assert.equal(await hidden('trial-canvas'),true,'failed preview clears old overlay');
  assert.equal(await hidden('trial-vitals'),true,'failed preview clears old health');
  assert.match(await text('trial-reason'), /未看到完整战斗界面/);
  assert.equal(await text('trial-hand'),'');
  await draw('preview-error-800');
  await evaluate('window.previewError=null;window.holdPreview=true;true');
  await upload();
  await until(()=>evaluate('typeof window.releasePreview==="function"'),'pending preview IPC');
  await close();
  await open();
  await evaluate('window.releasePreview();true');
  await sleep(60);
  assert.equal(await hidden('trial-canvas'),true,'stale response after closing');
  assert.equal(await text('trial-hand'),'');
  const series = reports.find(item => item.frames?.length === 9);
  if (series) {
    const tacticalFrames=reports.find(item => item.tacticalSeries)?.tacticalSeries.frames;
    await checkSeries({frames:series.frames,tacticalFrames,click,by,val,send,evaluate,hidden,text,viewport,draw,open,close,checkMarkers,root,file});
  } else console.log("No series JSON. Include sequence_of_originals_respects_breaks_and_pending_feedback in --nocapture.");
  await close();
  await noRuntime();
  await viewport(1060,740);
}
async function until(check,note) {for(let i=0;i<100;i++){const val=await check();if(val)return val;await sleep(55);}throw new Error('timeout '+note);}
(async()=>{
  await new Promise(r=>server.listen(0,'127.0.0.1',r));
  const url='http://127.0.0.1:'+server.address().port+'/';
  const chrome=spawn(executable,[
    '--headless=new','--disable-gpu','--disable-background-networking','--disable-component-update','--disable-sync',
    '--disable-extensions','--no-first-run','--no-default-browser-check',
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1','--remote-debugging-port=0',
    '--user-data-dir='+temp,'about:blank',
  ],{windowsHide:true,stdio:['ignore','ignore','pipe']});
  let ws,send;
  let browserUrl;
  chrome.stderr.on("data", chunk => {
    const match=/DevTools listening on (ws:\/\/127\.0\.0\.1:\d+\/\S+)/.exec(chunk.toString());
    if (match) browserUrl=new URL(match[1]);
  });
  try {
    const port=await until(()=>browserUrl?.port,'browser');
    const [page]=await new Promise((resolve,reject)=>http.get('http://127.0.0.1:'+port+'/json/list',res=>{let body='';res.on('data',data=>body+=data);res.on('end',()=>resolve(JSON.parse(body)));}).on('error',reject));
    ws=new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((r,reject)=>{ws.addEventListener('open',r,{once:true});ws.addEventListener('error',reject,{once:true})});
    const pending=new Map(), errors=[];
    let sequence=0;
    ws.addEventListener('message', e=>{
      const m=JSON.parse(e.data);
      if(m.id) {
        const pair=pending.get(m.id); pending.delete(m.id);
        if(m.error)pair.reject(new Error(m.error.message));else pair.resolve(m.result);
      }else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails);
      else if(m.method==='Runtime.consoleAPICalled'&&m.params.type==='error')errors.push(m.params.args);
    });
    send=(method,params={})=>new Promise((resolve,reject)=>{
      pending.set(++sequence,{resolve,reject});ws.send(JSON.stringify({id:sequence,method,params}));
    });
    const evaluate=async expression=>{
      const response=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
      if(response.exceptionDetails)throw new Error(JSON.stringify(response.exceptionDetails));
      return response.result.value;
    };
    const q=s=>'document.querySelector('+JSON.stringify(s)+')';
    const click=async s=>{await evaluate(q(s)+'.click();true');await sleep(30);};
    const val=async(s,v)=>await evaluate('(()=>{const e='+q(s)+';e.value='+JSON.stringify(v)+';e.dispatchEvent(new Event("input",{bubbles:true}));e.dispatchEvent(new Event("change",{bubbles:true}))})();true;');
    const viewport=(width,height)=>send('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});
    const draw=async name=>{
      await sleep(100);
      const sizes=await evaluate('[".top",".page:not([hidden])"].map(s=>{const t=document.querySelector(s);return [t.clientWidth,t.scrollWidth,t.clientHeight,t.scrollHeight]})');
      console.log(name,JSON.stringify(sizes));
      assert.ok(sizes.every(([w,sw])=>sw<=w),'horizontal overflow: '+name);
      if (/^battle-(live|tactical)/.test(name)) assert.ok(sizes[1][2]===sizes[1][3], 'battle panel scrolls: '+name);
      const {data}=await send('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});
      fs.writeFileSync(path.join(out,name+'.png'), Buffer.from(data,'base64'));
    };
    await send('Runtime.enable');
    await send('Page.enable');
    await viewport(1060,740);
    const openApp=async path=>{
      await send('Page.navigate',{url:url+path});
      await until(()=>evaluate('document.querySelector("#connect")?.disabled === false'),'app loaded');
    };
    await openApp('');
    const by = id => q("#" + id);
    const text = id => evaluate(by(id) + ".textContent");
    const hidden = id => evaluate(by(id) + ".hidden");
    const entry = selector => by('settings-frame') + '.contentDocument.querySelector(' + JSON.stringify(selector) + ')';
    const mode = async name => {
      await click('[data-page=settings]');
      await until(()=>evaluate(entry('[data-task=sortie]')+'?.hidden === false'),'entry editor');
      await evaluate(entry(name==='farm'?'[data-mode="0"]':name==='codex'?'[data-mode="1"]':'[data-task='+name+']')+'.click();true');
      await sleep(50);
    };
    const edit = (id,value) => evaluate('(()=>{const el='+entry('#'+id)+';el.value='+JSON.stringify(value)+';el.dispatchEvent(new Event("input",{bubbles:true}))})();true');
    const pay = () => evaluate(entry('#battle-entry-cost')+'.click();true');
    const strategy = name => click("[name=battle-strategy][value=" + name + "]");
    const requests = () => evaluate("window.requests");
    const start = async (button = '#run-start') => {
      await click(button);
      await until(() => evaluate("document.querySelector('#battle-config').disabled && !document.querySelector('#run-stop').hidden"), "started");
    };
    const stop = async () => {
      await click("#run-stop");
      await until(() => evaluate("!document.querySelector('#battle-config').disabled && !document.querySelector('#run-start').hidden"), "stopped");
    };
    const formClick = selector => evaluate(entry(selector)+'.click();true');
    const pick = async (id, value) => {
      await formClick("#"+id);
      await formClick('#picker-list [data-option-value="'+value+'"]');
    };
    if (process.argv.includes("--s4-filter")) {
      await openApp("?compact");
      await mode("codex");
      await pick("c40",9);
      await formClick('[data-page="equipment"]');
      const season = () => evaluate("window.lastScript?.seasonOptions");
      const summary = () => evaluate(entry("#goal-summary")+".textContent");
      const select = async name => {
        await pick("desire-card",name);
        await until(async()=>((await season())?.desireCards?.[0] || "")===name,"S4 card autosave");
      };
      await select("战后分析");
      assert.match(await evaluate(entry("#desire-type")+".textContent"),/随卡牌 · 探寻/);
      assert.match(await summary(),/战后分析/);
      await formClick("#desire-inheritance");
      await until(async()=> (await season()).desireInheritance?.length===2,"inheritance autosave");
      await select("");
      assert.deepEqual((await season()).desireTypes,[]);
      assert.equal((await season()).desireInheritance,undefined);
      assert.match(await summary(),/欲望卡 · 不指定/);
      await pick("desire-type","探寻");
      await formClick("#picker-close");
      await select("战后分析");
      await select("");
      assert.deepEqual((await season()).desireTypes,["探寻"]);
      assert.match(await summary(),/仅筛属性.*探寻/);
      await pick("desire-type","探寻");
      await formClick("#picker-close");
      await until(async()=> (await season()).desireTypes.length===0,"clear manual filter");
      assert.match(await summary(),/欲望卡 · 不指定/);
      assert.deepEqual(errors,[]);
      console.log("PASSED: S4 named card, inheritance, manual type, clear and autosave");
      return;
    }
    if (process.argv.includes("--task-validation")) {
      await mode("farm");
      await evaluate(entry('[data-page=events]')+'.click();true');
      await edit("event-remove-goal", "");
      await until(()=>evaluate(entry('#saved-state')+'.textContent.includes("尚未保存")'),"invalid farm draft");
      const saved = await evaluate("JSON.stringify(window.lastScript ?? null)");
      await click("[data-page=console]");
      await click("#connect");
      assert.equal(await evaluate("window.commands.includes('runtime_connect')"),true,"connection blocked by farm draft");
      await click("[data-page=battle]");
      await start("#battle-assist");
      assert.equal((await requests()).at(-1).battle.mode,"assist");
      await stop();
      await mode("sortie");
      assert.equal(await evaluate(entry("#sortie-fields")+".hidden"),false);
      await edit("battle-round-limit","0");
      assert.equal(await evaluate(by("run-start")+".disabled"),true);
      await edit("battle-round-limit","3");
      await start();
      assert.equal((await requests()).at(-1).battle.mode,"sortie");
      await stop();
      await mode("farm");
      assert.equal(await evaluate(entry("#event-remove-goal")+".value"),"");
      await click("#run-start");
      assert.match(await text("notice"),/尚未保存/);
      assert.equal(await evaluate(entry("#page-events")+".hidden"),false);
      assert.equal((await requests()).length,4,"invalid farm must not start using old settings");
      assert.equal(await evaluate("JSON.stringify(window.lastScript ?? null)"),saved);
      await edit("event-remove-goal","7");
      await start();
      assert.equal((await requests()).at(-1).battle.mode,"farm");
      assert.equal(await evaluate("window.lastScript.runOptions.eventRemoveGoal"),7);
      assert.deepEqual(errors,[]);
      console.log("PASSED: invalid farm draft, connect, assist, sortie, farm validation and save");
      return;
    }
    await draw("console-default-1060");
    await click("[data-page=resources]");
    await draw("settings-1060");
    await click("[data-page=console]");
    await click("[data-page=battle]");
    assert.deepEqual(await evaluate('Array.from(document.querySelectorAll("[name=battle-strategy]"),e=>e.value)'),['auto','yuki']);
    assert.equal(await evaluate('document.querySelector("[name=battle-strategy]:checked").value'),'auto');
    assert.equal(await evaluate('!!document.querySelector("#page-console [id^=battle-]")'),false);
    assert.equal(await evaluate(by('battle-assist')+'.disabled'),true);
    await draw("battle-idle-1060");
    await checkPreview({click, by, val, send, evaluate, hidden, text, viewport, draw});
    await click("#battle-connect");
    await click("#connect");
    await until(() => evaluate("!document.querySelector('#run-start').disabled"), "connected");
    assert.equal(await text("run-start"), "开始运行");
    assert.deepEqual(await requests(), []);
    await evaluate('window.holdControl=true;true');
    await click("#run-start");
    await until(()=>evaluate('typeof window.releaseControl==="function"'),'control pending');
    assert.equal(await evaluate(by('battle-preview-open')+'.disabled'),true,'preview locked during start');
    await evaluate('window.holdControl=false;window.releaseControl();true');
    await until(()=>evaluate('!document.querySelector("#run-stop").hidden'),'started');
    assert.deepEqual((await requests())[0], {action:"start",battle:{
      mode:"farm",strategy:"auto",priority:"balanced",target:"center",
      autoEndTurn:false,speedUp:false,acceptEntryCost:false,difficulty:null,roundLimit:1,
    }});
    assert.equal(await hidden("route-navigation"), false);
    await click("[data-page=battle]");
    await click("#run-pause");
    assert.equal(await hidden("run-resume"), false);
    await click("#run-resume");
    await stop();
    assert.deepEqual((await requests()).slice(1),[{action:"pause"},{action:"resume"},{action:"stop"}]);

    await viewport(800,600);
    await mode("sortie");
    assert.equal(await text("run-start"), "开始出击");
    assert.equal(await evaluate('!!document.querySelector("[name=battle-strategy][value=suggest]")'),false);
    const accepted=()=>evaluate(entry('#battle-entry-cost')+'.checked');
    const tabs=()=>evaluate(by('settings-frame')+'.contentDocument.querySelectorAll(".nav:not([hidden]) .nav-tabs button:not([hidden])").length');
    assert.equal(await tabs(),0);
    assert.equal(await evaluate(entry('#farm-panel')+'.hidden'),true);
    assert.equal(await accepted(), false);
    assert.equal(await evaluate(entry('#sortie-fields')+'.getClientRects().length>0'),true);
    await pay();
    assert.equal(await accepted(),true);
    await mode('codex');
    assert.equal(await tabs(),4);
    assert.equal(await evaluate(entry('#farm-panel')+'.hidden'),false);
    assert.equal(await accepted(),false,'switching task clears entry consent');
    await draw('codex-entry-800');
    await mode('sortie');
    assert.equal(await accepted(),false,'entry consent must be explicit on return');
    for (const invalid of ["", "0", "2.5", "100"]) {
      await edit("battle-round-limit",invalid);
      assert.equal(await evaluate(by("run-start")+".disabled"),true);
      await click("#run-start");
    }
    assert.equal((await requests()).length, 4);
    await edit("battle-round-limit","5");
    await edit("battle-difficulty","65");
    await draw("sortie-plan-800");
    await viewport(1060,740);
    await draw("sortie-entry-1060");
    await viewport(800,600);
    await click('[data-page=console]');
    assert.equal(await text('page-name'),'出击');
    assert.equal(await text("plan-reason"), "选路沿用常规路线权重");
    assert.equal(await text('goal-summary'),'0 / 5');
    assert.equal(await hidden('route-panel'),true);
    assert.equal(await text('checkpoint'),'友纪出牌');
    await click('[data-page=settings]');
    await pay();
    assert.equal(await accepted(),true);
    await click('[data-page=battle]');
    assert.equal(await hidden("battle-strategies"),true);
    await start();
    assert.deepEqual((await requests()).at(-1).battle,{
      mode:"sortie",strategy:"yuki",priority:"tactical",target:"center",
      autoEndTurn:true,speedUp:false,acceptEntryCost:true,difficulty:65,roundLimit:5,
    });
    assert.match(await text("battle-completion"), /2 \/ 5/);
    assert.equal(await evaluate(by('battle-preview-open')+'.disabled'),true);
    await click('#battle-preview-open');
    assert.equal(await evaluate(by('battle-preview')+'.open'),false);
    assert.match(await text("battle-counters"), /出击胜利1.*友纪出牌7/);
    assert.match(await text("battle-hand-remark"), /第 3 张/);
    assert.match(await text("battle-tactical"), /敌方行动倒数 2 \/ — \/ 0 \/ 10.*EP 5.*EGO 1、3 亮起/);
    assert.match(await text("battle-reason"), /行动点充足/);
    assert.ok((await text("battle-vitals")).includes("生命 3504 / 3504 · 护盾 77 · 状态图标 4"));
    await click("#battle-vitals button:nth-child(2)");
    assert.ok((await text("battle-vitals")).includes("生命 300 · 护盾 — · 韧性 35% · 状态图标 2"));
    await click("#battle-vitals button:nth-child(3)");
    assert.ok((await text("battle-vitals")).includes("生命 — · 护盾 0 · 韧性 — · 状态图标 —"));
    assert.equal(await evaluate('document.querySelector("#battle-vitals button:nth-child(3) meter").hidden'),true);
    await evaluate('Object.assign(window.snap.battle.enemyVitals[1],{hpPercent:74,statusIcons:5});true');
    await until(()=>evaluate('document.querySelector("#battle-vitals button:nth-child(3) strong").textContent==="74%"'),"health updates in place");
    assert.ok((await text("battle-vitals")).includes("生命 — · 护盾 0 · 韧性 — · 状态图标 5"));
    await click("#battle-vitals button:nth-child(1)");
    assert.equal(await text("run-pause"), "手动接管");
    assert.equal(await evaluate(entry('[data-task=current]')+' === null'),true);
    assert.equal(await evaluate(entry('[data-mode="0"]')+'.disabled'),true);
    assert.equal(await evaluate(by('battle-assist')+'.disabled'),true);
    await draw("battle-live-800");
    await click("[data-page=console]");
    assert.equal(await hidden("route-navigation"), false);
    assert.equal(await evaluate('!!document.querySelector("#page-console #battle-detail")'), false);
    assert.equal(await evaluate('!!document.querySelector("#page-battle #battle-detail")'), true);
    assert.equal(await text('decision-value'),'选择第 3 张攻击牌');
    assert.equal(await text('copy-quota'),'02:42');
    assert.equal(await text('progress-value'),'7');
    await draw("battle-console-800");
    await viewport(1060,740);
    await click("[data-page=battle]");
    await draw("battle-live-1060");
    await stop();
    assert.equal(await accepted(),false,'stopping the task clears entry consent');
    assert.equal(await evaluate(by('battle-preview-open')+'.disabled'),false);
    await start();
    assert.equal((await requests()).at(-1).battle.acceptEntryCost,false);
    await stop();

    await pay();
    await click('[data-page=battle]');
    await start("#battle-assist");
    assert.equal((await requests()).at(-1).battle.mode,"assist");
    assert.equal((await requests()).at(-1).battle.acceptEntryCost,false);
    await click("#battle-assist");
    await until(()=>evaluate('!document.querySelector("#run-start").hidden'),"assist stopped");
    assert.equal(await text("run-start"),"开始出击");
    assert.equal(await accepted(),false);
    await mode("farm");
    await click('[data-page=battle]');
    assert.equal(await hidden("battle-strategies"),false);
    await strategy("auto");
    await draw("battle-assist-1060");
    await start("#battle-assist");
    assert.equal(await evaluate(by('battle-assist')+'.getAttribute("aria-checked")'),"true");
    const advice=(await requests()).at(-1).battle;
    assert.equal(advice.strategy,"yuki");
    assert.equal(advice.priority,"tactical");
    assert.equal(advice.mode,"assist");
    assert.equal(advice.difficulty,null);
    assert.equal(advice.roundLimit,1);
    assert.equal(advice.autoEndTurn && !advice.speedUp,true);
    assert.equal(advice.acceptEntryCost,false);
    assert.equal(await text("battle-live-title"),"智能辅助");
    assert.match(await text("battle-readings"),/仅可手动/);
    assert.doesNotMatch(await text("battle-readings"),/自律未读/);
    assert.equal(await evaluate('document.querySelector("#battle-hand .battle-selected small").textContent'),"全体攻击");
    assert.deepEqual(await evaluate('Array.from(document.querySelectorAll("#battle-hand li"),item=>Array.from(item.querySelectorAll(".card-attribution"),el=>el.textContent))'),[
      ['头像 · 海德玛丽'],['牌表归属 · 米卡'],['头像 · 头像角色','牌表归属 · 牌表角色'],[],[],[]
    ]);
    assert.match(await evaluate('document.querySelector("#battle-hand li:nth-child(4)").title'), /没看清头像/);
    assert.match(await evaluate('document.querySelector("#battle-hand li").title'), /头像 · 海德玛丽.*牌表归属 · 海德玛丽/);
    assert.match(await evaluate('document.querySelector("#battle-hand .battle-selected").title'),/测试牌.*来源不同/);
    assert.doesNotMatch(await text("battle-hand"), /未核实/);
    await viewport(800,600);
    await draw("battle-tactical-800");
    await click("[data-page=console]");
    assert.equal(await hidden("page-battle"),true);
    await click("[data-page=battle]");
    await viewport(1060,740);
    await evaluate("Object.assign(window.snap.battle,{enemyCounts:[],ep:0,egoReady:[]});true");
    await until(()=>evaluate('document.querySelector("#battle-tactical").textContent === "EP 0"'), 'zero EP does not retain slots');
    await evaluate("Object.assign(window.snap.battle,{hand:[],handCount:null,ap:null,auto:null,manualLock:false,ep:null,teamVitals:null,enemyVitals:[],phase:'finished'});window.snap.state='paused';true");
    await until(() => hidden("battle-vitals"), "no stale health readings");
    await until(() => hidden("battle-hand-view"), "no stale hand");
    assert.equal(await hidden("battle-tactical"), true);
    assert.equal(await text("battle-tactical"), "");
    assert.equal(await text("battle-readings"),"");
    assert.equal(await hidden("run-resume"), true);
    await stop();
    assert.equal(await evaluate(by('battle-assist')+'.getAttribute("aria-checked")'),"false");
    assert.equal(await evaluate('document.querySelector("[name=battle-strategy]:checked").value'),"auto");
    await mode("farm");
    assert.equal(await tabs(),4);
    assert.equal(await evaluate(entry('[data-mode="0"]')+'.getAttribute("aria-pressed")'),'true');
    await draw('farm-entry-1060');
    await click('[data-page=battle]');
    await strategy("auto");
    await start();
    assert.equal((await requests()).at(-1).battle.strategy,"auto");
    await stop();
    await mode("sortie");
    await pay();
    await openApp("?ro");
    assert.equal(await text("run-start"), "开始出击");
    await click("[data-page=settings]");
    await until(()=>evaluate(entry('[data-task=sortie]')+'?.getAttribute("aria-pressed")==="true"'),'restored sortie');
    assert.equal(await accepted(),false);
    assert.equal(await evaluate(entry('#battle-difficulty')+'.value'),"65");
    assert.equal(await evaluate(entry('#battle-round-limit')+'.value'),"5");
    await click('[data-page=console]');
    await click("#connect");
    await click("[data-page=battle]");
    assert.equal(await evaluate(by('battle-assist')+'.disabled'),true);
    await click("#battle-assist");
    assert.equal(await hidden("run-start"),true);
    assert.deepEqual(await requests(), []);

    await openApp("?compact");
    await mode("codex");
    await pick("c40",9);
    await formClick('[data-page="equipment"]');
    await pick("desire-card","战后分析");
    await until(()=>evaluate('window.lastScript?.seasonOptions.desireCards[0]==="战后分析"'),"S4 card autosave");
    assert.deepEqual(await evaluate("window.lastScript.seasonOptions.desireTypes"),[]);
    assert.match(await evaluate(entry("#desire-type")+".textContent"),/随卡牌 · 探寻/);
    assert.deepEqual(await evaluate("[window.lastScript.runOptions.shopRefreshLimit,window.lastScript.runOptions.shopRefreshMinimum]"),[false,370]);
    await formClick('[data-page="preferences"]');
    assert.equal(await evaluate(entry("#shop-refresh-minimum")+".value"),"");
    assert.equal(await evaluate(entry("#shop-removal-minimum")+".value"),"145");
    assert.equal(await evaluate(entry("#meditation-minimum")+".closest('.field').hidden"),true);
    await formClick("#safe-meditation");
    assert.equal(await evaluate(entry("#meditation-minimum")+".closest('.field').hidden"),false);
    await edit("shop-refresh-minimum","200");
    await edit("shop-removal-minimum","0");
    await until(()=>evaluate("window.lastScript.runOptions.shopRefreshMinimum===200"),"shop autosave");
    assert.deepEqual(await evaluate("[window.lastScript.runOptions.shopRefreshLimit,window.lastScript.runOptions.shopRemovalLimit]"),[true,false]);
    await edit("shop-refresh-minimum","-2");
    await sleep(400);
    assert.equal(await evaluate("window.lastScript.runOptions.shopRefreshMinimum"),200);
    await edit("shop-refresh-minimum","");
    await until(()=>evaluate("!window.lastScript.runOptions.shopRefreshLimit"),"shop minimum cleared");
    await draw("compact-strategy");
    await formClick('[data-page="start"]');
    await pick("c40",8);
    await formClick('[data-page="preferences"]');
    if (!await evaluate("!!"+entry('#s3-shop-removal-timing'))) await formClick('#s3-simple-mode');
    await pick("s3-shop-removal-timing","off");
    assert.equal(await evaluate("!!"+entry('#s3-shop-gear-first')),false);
    await pick("s3-shop-removal-timing","normal");
    assert.equal(await evaluate("!!"+entry('#s3-shop-gear-first')),true);
    await pick("s3-waypoint-2-retry","0");
    assert.equal(await evaluate("!!"+entry('#s3-waypoint-2-octopus')),false);
    await pick("s3-waypoint-2-retry","2");
    assert.equal(await evaluate("!!"+entry('#s3-waypoint-2-octopus')),true);
    await draw("compact-s3");
    await formClick('[data-page="start"]');
    await pick("c40",1);
    await pick("c42",0);
    await formClick('[data-page="preferences"]');
    assert.equal(await evaluate(entry('#season-strategy')+".closest('.panel').hidden"),true);
    await until(()=>evaluate("window.lastScript?.values.c40 == 1"),"map autosave");
    await draw("compact-regular");
    await viewport(800,600);
    assert.equal(await evaluate(entry(".content")+".scrollWidth<="+entry(".content")+".clientWidth"),true);
    await draw("compact-regular-800");
    await viewport(1060,740);
    await click("[data-page=resources]");
    await click("#advanced-diagnostics summary");
    await click("#run-debug");
    assert.equal(await hidden("run-debug-recovery-row"),false);
    await click("[data-page=console]");
    await click("#connect");
    assert.equal(await hidden("route-panel"),false);
    await until(()=>evaluate('typeof window.runtimeEvent==="function"'),"runtime log listener");
    await evaluate('window.runtimeEvent({payload:{kind:"action",data:{attemptId:"1",actionName:"查看装备"}}});window.runtimeEvent({payload:{kind:"delivery",data:{attemptId:"1",report:"Sent"}}});true');
    assert.equal(await text("decision-delivery"),"已送达");
    assert.equal(await evaluate(by("decision-review")+".open"),false);
    assert.doesNotMatch(await text("log-entries"),/已送达/);
    await evaluate('window.runtimeEvent({payload:{kind:"action",data:{attemptId:"2",actionName:"查看卡牌"}}});window.runtimeEvent({payload:{kind:"delivery",data:{attemptId:"2",report:"NotSent"}}});true');
    assert.match(await text("log-entries"),/未发出/);
    assert.deepEqual(errors,[],'browser exceptions');
    console.log('PASSED');
  }finally{
    if (ws?.readyState === WebSocket.OPEN && send) {
      await send('Browser.close').catch(()=>{});
      ws.close();
    } else chrome.kill();
    server.close();
  }
})().catch(err=>{console.error(err);process.exitCode=1;});
