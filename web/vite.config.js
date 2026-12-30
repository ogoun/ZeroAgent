import { localePlugin } from './localize.mjs';
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

export default defineConfig(({mode}) => ({
  plugins: [svelte({compilerOptions: {discloseVersion: false}}),
    localePlugin(['artifact.js','templates.js','timeline.js','wiki.js'])],
  build: {
    // app.js загружается из index.html, снимок журнала только по запросу.
    modulePreload: false,
    outDir: '../crates/zero-agent/src/ui/assets' + (mode==='ru' ? '/ru' : ''),
    copyPublicDir: mode !== 'ru',
    emptyOutDir: false,
    reportCompressedSize: true,
    license: {fileName: 'licenses.txt'},
    rolldownOptions: {
      input: {app:'index.html',results:'results.js', projectNav:'navigation.js', training:'training.js', newProject:'newProject.js', access:'access.js', upgrade:'upgrade.js', devices:'devices.js', relaySetup:'relaySetup.js', sessionLink:'sessionLink.js', reference:'reference.js', viewMode:'viewMode.js', answerChoices:'answerChoices.js',taskMode:'taskMode.js',delivery:'delivery.js',
        knowledge:'knowledge.js', projects:'projects.js', skills:'skills.js', utilities:'utilities.js', utilityRecipe:'utilityRecipe.js', agenda:'agenda.js', models:'models.js', subscriptions:'subscriptions.js', evidence:'evidence.js', contextView:'contextView.js', progressView:'progressView.js', resources:'resources.js', taskDetails:'taskDetails.js', feedCard:'feedCard.js', commands:'commands.js', workspace:'workspace.js', finder:'finder.js', fileRecords:'fileRecords.js', fileStudies:'fileStudies.js', fileCompare:'fileCompare.js', policyView:'policyView.js', operators:'operators.js', operatorNodes:'operatorNodes.js', operatorDirectory:'operatorDirectory.js', operatorTasks:'operatorTasks.js', operatorFleet:'operatorFleet.js', operatorAlerts:'operatorAlerts.js', operatorInstall:'operatorInstall.js', operatorRoute:'operatorRoute.js', auditView:'auditView.js', fileChecks:'fileChecks.js', fileText:'fileText.js', fileFind:'fileFind.js', fileMigrations:'fileMigrations.js', fileEditor:'fileEditor.js', fileHistory:'fileHistory.js', fileNotes:'fileNotes.js', fileExcerpt:'fileExcerpt.js', fileReplay:'fileReplay.js', projectMemory:'projectMemory.js',agentImport:'agentImport.js',reportReview:'reportReview.js', memoryHistory:'memoryHistory.js', peers:'peers.js', settings:'settings.js', memory:'memory.js', markdown:'markdown.js', attachment:'attachment.js',uploads:'uploads.js',csv:'csv.js', dictation:'dictation.js'},
      output: {chunkFileNames:'[name].js',entryFileNames: '[name].js', assetFileNames: 'app[extname]'}
    }
  }
}));
