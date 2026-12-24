import { mount } from 'svelte'
import '../../src/app.css'
import Harness from './split-harness.svelte'

mount(Harness, { target: document.getElementById('app')! })
