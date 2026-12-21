import {test, expect} from '@playwright/test';
import {readFileSync,writeFileSync,mkdirSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

for(const scenario of ['names','directory','index','nested','cwd']){
  test('restore under a project subdirectory, '+scenario,async({page},info)=>{
    const args=scenario==='directory'?{cmd:'git -C src restore .'}:
      scenario==='cwd'?{cmd:'git checkout -- tracked.txt',cwd:'src/lib'}:
      {cmd:'git -C src -C lib restore -- tracked.txt'};
    const tool={index:0,id:'restore',type:'function',function:{name:'bash',arguments:JSON.stringify(args)}};
    await withLocalModel(page,info,()=>tool,async({cwd,home,ready})=>{
      const env=Object.fromEntries(Object.entries(process.env).filter(([key])=>!key.toUpperCase().startsWith('GIT_')));
      Object.assign(env,{HOME:home,USERPROFILE:home,GIT_CONFIG_NOSYSTEM:'1'});
      const git=(...args)=>execFileSync('git',['-c','user.name=Test','-c','user.email=test@example.invalid',
        '-c','commit.gpgSign=false',...args],{cwd,env,windowsHide:true});
      const files=['src/lib/tracked.txt','src/other.txt','src2/outside.txt','tracked.txt'];
      git('init','-q');
      mkdirSync(resolve(cwd,'src/lib'),{recursive:true});
      mkdirSync(resolve(cwd,'src2'));
      for(const file of files)writeFileSync(resolve(cwd,file),'before');
      git('add','--',...files);
      git('commit','-qm','initial');
      for(const file of files)writeFileSync(resolve(cwd,file),'edited');
      await page.setViewportSize({width:390,height:780});
      await page.getByLabel('Задача',{exact:true}).fill('Верни изменения в подпапке');
      await page.getByLabel('Отправить',{exact:true}).click();
      const warning=page.locator('.warning');
      const directory=scenario==='directory';
      await expect(warning).toContainText('Путей затронуто '+(directory?2:1),{timeout:10000});
      await expect(warning).toContainText(files[0]);
      await expect(warning).not.toContainText(files[2]);
      if(directory)await expect(warning).toContainText(files[1]);
      else await expect(warning).not.toContainText(files[1]);
      await expect(page.getByText('Отмена (N)')).toBeFocused();
      await page.reload();
      await expect(warning).toContainText(files[0]);
      if(scenario==='index'||scenario==='nested'){
        writeFileSync(resolve(cwd,files[0]),'staged');
        if(scenario==='nested'){
          git('-C','src','init','-q');
          git('-C','src','add','--','lib/tracked.txt');
        }else git('add','--',files[0]);
        writeFileSync(resolve(cwd,files[0]),'edited');
      }
      await page.getByText('Продолжить (y)').click();
      const denied=['nested','index'].includes(scenario);
      if(!denied){
        await expect(page.locator('article.decision')).toHaveText(['Разрешение записано в журнал.']);
        await expect(page.locator('article.tool summary').filter({hasText:/bash · Завершено/}))
          .toHaveCount(1,{timeout:15000});
      }
      await ready();
      expect(files.map(name=>readFileSync(resolve(cwd,name),'utf8')))
        .toEqual([denied?'edited':'before',directory?'before':'edited','edited','edited']);
    });
  });
}
