import { open, save } from '@tauri-apps/plugin-dialog';
import { flushSettings, setSettingsPath } from './config-storage';
import { invoke } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import * as ai from './ai';
import type { TermSession } from './terminal';
import type { SshProfile } from './main';

export async function checkRelease(automatic = false) {
  const signed = await invoke<string|null>('signed_update',{version:null});
  if (signed != null) {
    if (!signed) { if (!automatic) alert('已是最新版本'); return; }
    if (confirm('安装签名版本 '+signed+' 并重启？请先保存工作并结束传输。')) {
      await Promise.all([ai.flushHistory(),flushSettings()]);
      await invoke('signed_update',{version:signed});
    }
    return;
  }
  const [current, latest] = await Promise.all([getVersion(), invoke<string>('latest_release')]);
  const tag = latest.replace(/^v/, '');
  if (!/^\d+\.\d+\.\d+$/.test(tag)) throw Error('无法识别发布版本');
  if (tag.localeCompare(current, 'en', {numeric:true}) <= 0) {
    if (!automatic) alert('当前版本已是最新 · ' + current);
    return;
  }
  if (confirm('发现新版本 ' + latest + '，当前为 ' + current + '。打开官方下载页？'))
    await invoke('open_external_target',{target:'https://github.com/wushuang3625/wterm/releases/latest'});
}

export function workbenchCommands(active:()=>TermSession|undefined, profiles:SshProfile[], connect:(p:SshProfile)=>Promise<void>) {
  function command(label:string, detail:string, action:()=>unknown) {
    return {label, detail, keywords:detail, run:async()=>{try {await action();} catch(e){alert(String(e));}}};
  }
  function ssh(){
    const s=active();
    if(!s?.profile || s.status!=='connected') throw Error('请先连接 SSH');
    return s;
  }
  return [
    ...(['local','remote','dynamic'] as const).map(mode=>{
      const remote=mode==='remote', dynamic=mode==='dynamic';
      const label=remote?'SSH 远程端口转发':dynamic?'SSH 动态转发 SOCKS5':'SSH 本地端口转发';
      return command(label,mode+' forwarding · 启动 / 停止',async()=>{
        const sid=ssh().id;
        const raw=prompt((remote?'远程':'本机')+'监听端口 · 127.0.0.1 · 输入负数停止转发',dynamic?'1080':remote?'18080':'13306');
        if(!raw)return;
        if(!/^-?\d+$/.test(raw)||!Number(raw)||Math.abs(Number(raw))>65535)throw Error('端口范围 1–65535');
        const local=Math.abs(Number(raw)), stop=Number(raw)<0;
        const host=stop?'':dynamic?'socks5':prompt(remote?'本机侧目标主机':'远程侧目标主机','127.0.0.1')?.trim();
        if(!stop&&!host)return;
        const port=stop||dynamic?0:Number(prompt('目标端口',remote?'8080':'3306'));
        if(!stop&&!dynamic&&(!Number.isInteger(port)||port<1||port>65535))return;
        await invoke('forward_port',{sid,local,host,port,mode});
        alert(stop?'已停止转发':label+' · 127.0.0.1:'+local);
      });
    }),
    command('服务器监控','Linux · 负载、内存、磁盘、进程',()=>{
      const s=ssh(), dialog=document.createElement('dialog'), pre=document.createElement('pre');
      dialog.className='workbench-dialog';
      dialog.innerHTML='<button>关闭</button> <button>交给 AI 排查</button><h3></h3>';
      dialog.querySelector('h3')!.textContent=s.title;
      dialog.append(pre); document.body.append(dialog);dialog.showModal();
      const [close,ask]=dialog.querySelectorAll('button');
      close.onclick=()=>dialog.close();
      ask.onclick=()=>{if(active()!==s)return;dialog.close();ai.prepareSelection(pre.textContent||'','diagnose',s.id)};
      let timer=0;
      dialog.onclose=()=>{clearTimeout(timer);dialog.remove()};
      async function refresh(){
        ask.disabled=true;
        try{pre.textContent=await invoke<string>('server_stats',{sid:s.id});ask.disabled=false;}
        catch(e){pre.textContent=String(e);return;}
        if(dialog.open)timer=window.setTimeout(refresh,5000);
      }
      void refresh();
    }),
    command('AI 排查当前终端','最近 60 行 · 发送前可编辑',()=>{
      const s=active();if(!s)return;
      const buf=s.term.buffer.active, lines:string[]=[];
      for(let i=Math.max(0,buf.length-60);i<buf.length;i++)lines.push(buf.getLine(i)?.translateToString(true)||'');
      ai.prepareSelection(lines.join('\n').slice(-6000),'diagnose',s.id);
    }),
    command('连接树侧栏','SSH · 按分组展开',()=>{
      const old=document.querySelector('.connection-tree');
      if(old){old.remove();return;}
      const root=document.createElement('aside');root.className='connection-tree workbench-dialog';
      root.innerHTML='<button>关闭</button><h3>SSH 连接</h3>';root.querySelector('button')!.onclick=()=>root.remove();
      const groups=new Map<string,HTMLElement>();
      for(const p of profiles){
        let node:HTMLElement=root,path='';
        for(const name of (p.group||'未分组').split('/').map(v=>v.trim()).filter(Boolean)){
          path+='/'+name;
          if(!groups.has(path)){
            const group=document.createElement('details'),summary=document.createElement('summary');
            summary.textContent=name;group.open=true;group.append(summary);node.append(group);groups.set(path,group);
          }
          node=groups.get(path)!;
        }
        const button=document.createElement('button');button.textContent=p.name;button.title=p.username+'@'+p.host;
        button.onclick=()=>void connect(p).catch(e=>alert(String(e)));node.append(button);
      }
      document.body.append(root);
    }),
    command('同步偏好设置','共享目录 · 创建或使用已有 JSON',async()=>{
      const create=confirm('确定将在同步目录创建配置。取消可选择已有配置。仅同步偏好和收藏，请使用受信任的私有目录。');
      const filters=[{name:'wterm JSON',extensions:['json']}];
      if(create){
        const file=await save({defaultPath:'wterm-settings.json',filters});
        if(file)await setSettingsPath(file);
      }else{
        const file=await open({multiple:false,filters});
        if(!file||!confirm('采用此配置并重新加载？当前终端会中断，请先保存工作。'))return;
        await Promise.all([ai.flushHistory(),flushSettings()]);
        await invoke('use_shared_settings',{file});
        location.reload();
      }
    }),
    command('检查更新','GitHub Releases',()=>checkRelease()),
    command('启动时自动检查更新','开关 · 访问 GitHub',()=>{
      if(confirm('启动时访问 GitHub 查询新版本？取消将关闭自动检查。'))localStorage.setItem('autoRelease','1');
      else localStorage.removeItem('autoRelease');
    })
  ];
}
