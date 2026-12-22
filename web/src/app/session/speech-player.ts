import { Component, input } from '@angular/core';
import type { Speech } from './speech';

/** The state of reading aloud, and once all audio is there, a player for it. */
@Component({
  selector: 'app-speech-player',
  template: `
    @if (speech().error(); as error) {
      <span class="status">Cannot read aloud: {{ error }}</span>
    } @else if (speech().url(); as url) {
      <audio
        controls
        [src]="url"
        (loadedmetadata)="takeOver($any($event.target))"
        (play)="speech().stopStream()"
      ></audio>
    } @else if (!speech().received()) {
      <span class="status">Preparing audio…</span>
    } @else {
      <span class="status">Streaming, {{ speech().received().toFixed(0) }} s so far…</span>
    }
  `,
  styles: `
    :host {
      display: block;
      margin: 4px 0;
    }
    audio {
      display: block;
      width: 100%;
      margin-bottom: 6px;
    }
    .status {
      display: flex;
      align-items: center;
      min-height: 26px;
      font-size: 0.8em;
      opacity: 0.7;
    }
  `,
})
export class SpeechPlayer {
  readonly speech = input.required<Speech>();

  /** The whole audio is there: the player goes on where the stream is. */
  protected takeOver(audio: HTMLAudioElement) {
    const speech = this.speech();
    const at = speech.position();
    // Played to the end already; starting would begin again from the top.
    if (at >= audio.duration - 0.1) return speech.stopStream();
    audio.currentTime = at;
    audio.play().catch(() => {});
  }
}
