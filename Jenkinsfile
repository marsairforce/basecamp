// Thin wrapper ONLY. All pipeline logic lives in scripts/ so the same
// CI runs on a laptop, in Gogs hooks, or anywhere else. If Jenkins
// goes away, nothing here is lost.
pipeline {
    agent any
    stages {
        stage('CI')   { steps { sh 'scripts/ci.sh' } }
        stage('SBOM') { steps { sh 'scripts/sbom.sh' } }
        stage('CVE')  { steps { sh 'scripts/cve-scan.sh' } }
    }
    post {
        always { archiveArtifacts artifacts: 'sbom/*.json', allowEmptyArchive: true }
    }
}
