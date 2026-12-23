import Link from '@docusaurus/Link';
import CodeBlock from '@theme/CodeBlock';
import styles from './styles.module.css';

const presenceThunder = `import presence;

asset thunder: Audio = "assets/thunder.wav";

node foh;

@foh signal sensor: Signal<F64> = 0.0;

@foh let room = presence::Presence {
    sensor: sensor;
    threshold: 0.5;
    hold: 500ms;
    initially_present: false;
};

@foh let sound = audio.player(asset: thunder);

on room.enter {
    sound.play();
}`;

const sections = [
  {
    title: 'Tutorial',
    description:
      'Build a presence-triggered thunder cue step by step, from your first program to virtual-time tests.',
    to: '/tutorial/',
    action: 'Start the tutorial',
  },
  {
    title: 'Language reference',
    description:
      'The implemented syntax, types, modules, packages, time model and testing tools.',
    to: '/reference/',
    action: 'Open the reference',
  },
  {
    title: 'Cookbook',
    description:
      'Runnable recipes for presence, audio, lighting, operator panels, validation and deployment.',
    to: '/cookbook/',
    action: 'Browse recipes',
  },
];

export default function Home() {
  return (
    <div className={styles.page}>
      <section className={styles.hero}>
        <div className={styles.heroCopy}>
          <p className={styles.eyebrow}>Early preview · Documentation</p>
          <h1 className={styles.title}>
            Build time-aware shows as dataflow.
          </h1>
          <p className={styles.lead}>
            Fugue is a Rust-native language and runtime for show control,
            installations, audio, video and device orchestration. Learn the
            implemented language with a hands-on tutorial, a precise reference
            and recipes you can run.
          </p>
          <div className={styles.actions}>
            <Link className={styles.primaryButton} to="/tutorial/">
              Start the tutorial
            </Link>
            <Link className={styles.secondaryButton} to="/reference/">
              Read the language reference
            </Link>
          </div>
          <p className={styles.sourceNote}>
            The CLI is currently built from a source checkout; prebuilt binaries
            are not available yet.
          </p>
        </div>

        <div className={styles.codePanel}>
          <div className={styles.codeHeader}>
            <span className={styles.codeDots} aria-hidden="true">
              <span />
              <span />
              <span />
            </span>
            <span className={styles.codeFilename}>
              presence-thunder.fugue
            </span>
          </div>
          <CodeBlock language="fugue" className={styles.codeBlock}>
            {presenceThunder}
          </CodeBlock>
        </div>
      </section>

      <section aria-labelledby="explore-heading" className={styles.section}>
        <div className={styles.sectionHeading}>
          <p className={styles.sectionEyebrow}>Explore</p>
          <h2 id="explore-heading">Three ways into Fugue</h2>
        </div>
        <div className={styles.cards}>
          {sections.map((section) => (
            <article className={styles.card} key={section.to}>
              <h3 className={styles.cardTitle}>{section.title}</h3>
              <p className={styles.cardText}>{section.description}</p>
              <Link className={styles.cardLink} to={section.to}>
                {section.action} →
              </Link>
            </article>
          ))}
        </div>
      </section>

      <aside className={styles.status}>
        <strong>About these docs.</strong> The reference covers the implemented
        language subset. The 0.3 design draft describes a broader language and
        is not presented here as shipped syntax.
      </aside>
    </div>
  );
}
